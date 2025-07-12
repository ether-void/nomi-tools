// ABOUTME: Message repository for CRUD operations with encryption and deduplication
// ABOUTME: Handles bulk operations, sync state management, and atomic transactions

use crate::config::DatabaseConfig;
use crate::database::{DatabaseConnection, EncryptionManager, PoolSize};
use crate::nomi::{Message, EncryptedMessage};
use crate::logging::{Metrics, metric_names, Timer};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use sqlx::{Postgres, Transaction, Row};

/// Repository for message CRUD operations
#[derive(Debug, Clone)]
pub struct MessageRepository {
    connection: DatabaseConnection,
    encryption_manager: EncryptionManager,
}

/// Sync state information for tracking message synchronization
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncState {
    pub nomi_id: String,
    pub last_message_id: Option<String>,
    pub last_sync_timestamp: DateTime<Utc>,
    pub status: SyncStatus,
    pub message_count: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SyncStatus {
    NotStarted,
    InProgress,
    Completed,
    Failed { error: String },
}

/// Query options for message retrieval
#[derive(Debug, Clone, Default)]
pub struct MessageQuery {
    pub nomi_id: Option<String>,
    pub since_timestamp: Option<DateTime<Utc>>,
    pub until_timestamp: Option<DateTime<Utc>>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

impl MessageRepository {
    /// Create new repository from database configuration
    pub async fn new(config: &DatabaseConfig) -> Result<Self> {
        let connection = DatabaseConnection::new(config.clone()).await?;
        let encryption_manager = EncryptionManager::new(&config.encryption_key)?;
        
        Ok(Self {
            connection,
            encryption_manager,
        })
    }

    /// Create repository with specific pool sizing for performance tuning
    pub async fn new_with_pool_size(config: &DatabaseConfig, pool_size: PoolSize) -> Result<Self> {
        let connection = DatabaseConnection::new_with_pool_size(config.clone(), pool_size).await?;
        let encryption_manager = EncryptionManager::new(&config.encryption_key)?;
        
        Ok(Self {
            connection,
            encryption_manager,
        })
    }

    /// Insert a single message with automatic encryption and deduplication
    pub async fn insert_message(&self, message: &Message) -> Result<bool> {
        let timer = Timer::start(metric_names::DB_QUERY_DURATION);
        
        let encrypted = message.to_encrypted(&self.encryption_manager)
            .map_err(|e| anyhow::anyhow!("Failed to encrypt message: {}", e))?;

        let result = sqlx::query(
            r#"
            INSERT INTO messages (id, nomi_id, content, timestamp, sender, metadata, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, NOW(), NOW())
            ON CONFLICT (id) DO NOTHING
            "#
        )
        .bind(&encrypted.id)
        .bind(&encrypted.nomi_id)
        .bind(encrypted.encrypted_content.as_ref().map(|c| &c.data))
        .bind(&encrypted.timestamp)
        .bind(&encrypted.sender)
        .bind(serde_json::to_value(&encrypted.encrypted_metadata).context("Failed to serialize metadata")?)
        .execute(self.connection.pool())
        .await
        .context("Failed to insert message")?;

        timer.stop();
        let was_inserted = result.rows_affected() > 0;
        
        if was_inserted {
            tracing::debug!(
                message_id = %message.id,
                nomi_id = %message.nomi_id,
                "Message inserted successfully"
            );
        } else {
            tracing::debug!(
                message_id = %message.id,
                nomi_id = %message.nomi_id,
                "Message already exists, skipped"
            );
        }

        Ok(was_inserted)
    }

    /// Bulk insert messages with transaction support for performance
    pub async fn bulk_insert_messages(&self, messages: &[Message]) -> Result<BulkInsertResult> {
        if messages.is_empty() {
            return Ok(BulkInsertResult {
                total_processed: 0,
                inserted_count: 0,
                duplicate_count: 0,
                failed_count: 0,
            });
        }

        let timer = Timer::start(metric_names::DB_QUERY_DURATION);
        tracing::debug!(
            message_count = messages.len(),
            "Starting bulk message insert"
        );

        let mut tx = self.connection.pool().begin().await
            .context("Failed to start transaction")?;

        let mut inserted_count = 0;
        let mut duplicate_count = 0;
        let mut failed_count = 0;

        for message in messages {
            match self.insert_message_in_transaction(&mut tx, message).await {
                Ok(was_inserted) => {
                    if was_inserted {
                        inserted_count += 1;
                    } else {
                        duplicate_count += 1;
                    }
                }
                Err(e) => {
                    failed_count += 1;
                    tracing::warn!(
                        message_id = %message.id,
                        error = %e,
                        "Failed to insert message in bulk operation"
                    );
                }
            }
        }

        if failed_count > 0 {
            tx.rollback().await.context("Failed to rollback transaction")?;
            Metrics::counter(metric_names::DB_ERROR, 1);
            tracing::error!(
                total = messages.len(),
                failed = failed_count,
                "Bulk insert failed, transaction rolled back"
            );
            return Err(anyhow::anyhow!("Bulk insert failed with {} errors", failed_count));
        }

        tx.commit().await.context("Failed to commit transaction")?;
        timer.stop();

        tracing::info!(
            total_processed = messages.len(),
            inserted = inserted_count,
            duplicates = duplicate_count,
            "Bulk message insert completed successfully"
        );

        Ok(BulkInsertResult {
            total_processed: messages.len(),
            inserted_count,
            duplicate_count,
            failed_count,
        })
    }

    /// Insert message within an existing transaction
    async fn insert_message_in_transaction(
        &self,
        tx: &mut Transaction<'_, Postgres>,
        message: &Message,
    ) -> Result<bool> {
        let encrypted = message.to_encrypted(&self.encryption_manager)
            .map_err(|e| anyhow::anyhow!("Failed to encrypt message: {}", e))?;

        let result = sqlx::query(
            r#"
            INSERT INTO messages (id, nomi_id, content, timestamp, sender, metadata, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, $6, NOW(), NOW())
            ON CONFLICT (id) DO NOTHING
            "#
        )
        .bind(&encrypted.id)
        .bind(&encrypted.nomi_id)
        .bind(encrypted.encrypted_content.as_ref().map(|c| &c.data))
        .bind(&encrypted.timestamp)
        .bind(&encrypted.sender)
        .bind(serde_json::to_value(&encrypted.encrypted_metadata).context("Failed to serialize metadata")?)
        .execute(&mut **tx)
        .await
        .context("Failed to insert message in transaction")?;

        Ok(result.rows_affected() > 0)
    }

    /// Retrieve messages with automatic decryption
    pub async fn get_messages(&self, query: &MessageQuery) -> Result<Vec<Message>> {
        let mut sql = "SELECT id, nomi_id, content, timestamp, sender, metadata FROM messages WHERE 1=1".to_string();
        let mut conditions = Vec::new();
        let mut param_count = 0;

        if let Some(_nomi_id) = &query.nomi_id {
            param_count += 1;
            conditions.push(format!("nomi_id = ${}", param_count));
        }

        if let Some(_since) = &query.since_timestamp {
            param_count += 1;
            conditions.push(format!("timestamp >= ${}", param_count));
        }

        if let Some(_until) = &query.until_timestamp {
            param_count += 1;
            conditions.push(format!("timestamp <= ${}", param_count));
        }

        if !conditions.is_empty() {
            sql.push_str(" AND ");
            sql.push_str(&conditions.join(" AND "));
        }

        sql.push_str(" ORDER BY timestamp ASC");

        if let Some(_limit) = query.limit {
            param_count += 1;
            sql.push_str(&format!(" LIMIT ${}", param_count));
        }

        if let Some(_offset) = query.offset {
            param_count += 1;
            sql.push_str(&format!(" OFFSET ${}", param_count));
        }

        let mut query_builder = sqlx::query(&sql);

        if let Some(nomi_id) = &query.nomi_id {
            query_builder = query_builder.bind(nomi_id);
        }
        if let Some(since) = &query.since_timestamp {
            query_builder = query_builder.bind(since);
        }
        if let Some(until) = &query.until_timestamp {
            query_builder = query_builder.bind(until);
        }
        if let Some(limit) = query.limit {
            query_builder = query_builder.bind(limit);
        }
        if let Some(offset) = query.offset {
            query_builder = query_builder.bind(offset);
        }

        println!("sql: {}", sql);

        let rows = query_builder
            .fetch_all(self.connection.pool())
            .await
            .context("Failed to fetch messages")?;

        let mut messages = Vec::new();
        for row in rows {
            let encrypted_message = self.row_to_encrypted_message(row)?;
            let message = Message::from_encrypted(&encrypted_message, &self.encryption_manager)
                .map_err(|e| anyhow::anyhow!("Failed to decrypt message: {}", e))?;
            messages.push(message);
        }

        Ok(messages)
    }

    /// Get a single message by ID
    pub async fn get_message_by_id(&self, message_id: &str) -> Result<Option<Message>> {
        let row = sqlx::query(
            "SELECT id, nomi_id, content, timestamp, sender, metadata FROM messages WHERE id = $1"
        )
        .bind(message_id)
        .fetch_optional(self.connection.pool())
        .await
        .context("Failed to fetch message by ID")?;

        if let Some(row) = row {
            let encrypted_message = self.row_to_encrypted_message(row)?;

            let message = Message::from_encrypted(&encrypted_message, &self.encryption_manager)
                .map_err(|e| anyhow::anyhow!("Failed to decrypt message: {}", e))?;
            Ok(Some(message))
        } else {
            Ok(None)
        }
    }

    /// Update a message (encrypts automatically)
    pub async fn update_message(&self, message: &Message) -> Result<bool> {
        let encrypted = message.to_encrypted(&self.encryption_manager)
            .map_err(|e| anyhow::anyhow!("Failed to encrypt message: {}", e))?;

        let result = sqlx::query(
            r#"
            UPDATE messages 
            SET nomi_id = $2, content = $3, timestamp = $4, sender = $5, metadata = $6, updated_at = NOW()
            WHERE id = $1
            "#
        )
        .bind(&encrypted.id)
        .bind(&encrypted.nomi_id)
        .bind(encrypted.encrypted_content.as_ref().map(|c| &c.data))
        .bind(&encrypted.timestamp)
        .bind(&encrypted.sender)
        .bind(serde_json::to_value(&encrypted.encrypted_metadata).context("Failed to serialize metadata")?)
        .execute(self.connection.pool())
        .await
        .context("Failed to update message")?;

        Ok(result.rows_affected() > 0)
    }

    /// Delete a message by ID
    pub async fn delete_message(&self, message_id: &str) -> Result<bool> {
        let result = sqlx::query("DELETE FROM messages WHERE id = $1")
            .bind(message_id)
            .execute(self.connection.pool())
            .await
            .context("Failed to delete message")?;

        Ok(result.rows_affected() > 0)
    }

    /// Get sync state for a specific nomi
    pub async fn get_sync_state(&self, nomi_id: &str) -> Result<Option<SyncState>> {
        let row = sqlx::query(
            r#"
            SELECT nomi_id, last_message_id, last_sync_timestamp, status, message_count
            FROM sync_states WHERE nomi_id = $1
            "#
        )
        .bind(nomi_id)
        .fetch_optional(self.connection.pool())
        .await
        .context("Failed to fetch sync state")?;

        if let Some(row) = row {
            let status = serde_json::from_str(&row.get::<String, _>("status"))
                .context("Failed to deserialize sync status")?;

            Ok(Some(SyncState {
                nomi_id: row.get("nomi_id"),
                last_message_id: row.get("last_message_id"),
                last_sync_timestamp: row.get("last_sync_timestamp"),
                status,
                message_count: row.get("message_count"),
            }))
        } else {
            Ok(None)
        }
    }

    /// Update sync state for a nomi
    pub async fn update_sync_state(&self, sync_state: &SyncState) -> Result<()> {
        let status_json = serde_json::to_string(&sync_state.status)
            .context("Failed to serialize sync status")?;

        sqlx::query(
            r#"
            INSERT INTO sync_states (nomi_id, last_message_id, last_sync_timestamp, status, message_count, created_at, updated_at)
            VALUES ($1, $2, $3, $4, $5, NOW(), NOW())
            ON CONFLICT (nomi_id) DO UPDATE SET
                last_message_id = EXCLUDED.last_message_id,
                last_sync_timestamp = EXCLUDED.last_sync_timestamp,
                status = EXCLUDED.status,
                message_count = EXCLUDED.message_count,
                updated_at = NOW()
            "#
        )
        .bind(&sync_state.nomi_id)
        .bind(&sync_state.last_message_id)
        .bind(&sync_state.last_sync_timestamp)
        .bind(&status_json)
        .bind(&sync_state.message_count)
        .execute(self.connection.pool())
        .await
        .context("Failed to update sync state")?;

        Ok(())
    }

    /// Get message count for a specific nomi
    pub async fn get_message_count(&self, nomi_id: &str) -> Result<i64> {
        let row = sqlx::query(
            "SELECT COUNT(*) as count FROM messages WHERE nomi_id = $1"
        )
        .bind(nomi_id)
        .fetch_one(self.connection.pool())
        .await
        .context("Failed to count messages")?;

        Ok(row.get::<i64, _>("count"))
    }

    /// Get total message count across all nomis
    pub async fn get_total_message_count(&self) -> Result<u64> {
        let row = sqlx::query("SELECT COUNT(*) as count FROM messages")
            .fetch_one(self.connection.pool())
            .await
            .context("Failed to count total messages")?;

        Ok(row.get::<i64, _>("count") as u64)
    }

    /// Get count of unique nomis
    pub async fn get_unique_nomi_count(&self) -> Result<u32> {
        let row = sqlx::query("SELECT COUNT(DISTINCT nomi_id) as count FROM messages")
            .fetch_one(self.connection.pool())
            .await
            .context("Failed to count unique nomis")?;

        Ok(row.get::<i64, _>("count") as u32)
    }

    /// Get list of unique nomi IDs
    pub async fn get_unique_nomis(&self) -> Result<Vec<String>> {
        let rows = sqlx::query("SELECT DISTINCT nomi_id FROM messages ORDER BY nomi_id")
            .fetch_all(self.connection.pool())
            .await
            .context("Failed to get unique nomis")?;

        Ok(rows.into_iter().map(|row| row.get::<String, _>("nomi_id")).collect())
    }

    /// Get date range of messages across all nomis
    pub async fn get_message_date_range(&self) -> Result<Option<(DateTime<Utc>, DateTime<Utc>)>> {
        let row = sqlx::query("SELECT MIN(timestamp) as min_date, MAX(timestamp) as max_date FROM messages")
            .fetch_one(self.connection.pool())
            .await
            .context("Failed to get message date range")?;

        let min_date: Option<DateTime<Utc>> = row.get("min_date");
        let max_date: Option<DateTime<Utc>> = row.get("max_date");

        match (min_date, max_date) {
            (Some(min), Some(max)) => Ok(Some((min, max))),
            _ => Ok(None),
        }
    }

    /// Get date range of messages for a specific nomi
    pub async fn get_nomi_date_range(&self, nomi_id: &str) -> Result<Option<(DateTime<Utc>, DateTime<Utc>)>> {
        let row = sqlx::query(
            "SELECT MIN(timestamp) as min_date, MAX(timestamp) as max_date FROM messages WHERE nomi_id = $1"
        )
        .bind(nomi_id)
        .fetch_one(self.connection.pool())
        .await
        .context("Failed to get nomi date range")?;

        let min_date: Option<DateTime<Utc>> = row.get("min_date");
        let max_date: Option<DateTime<Utc>> = row.get("max_date");

        match (min_date, max_date) {
            (Some(min), Some(max)) => Ok(Some((min, max))),
            _ => Ok(None),
        }
    }

    /// Get sync statistics (last sync time, sync count)
    pub async fn get_sync_statistics(&self) -> Result<(Option<DateTime<Utc>>, u32)> {
        // This would typically come from a sync_history table
        // For now, we'll approximate from the most recent message timestamp
        let row = sqlx::query("SELECT MAX(timestamp) as last_sync FROM messages")
            .fetch_one(self.connection.pool())
            .await
            .context("Failed to get sync statistics")?;

        let last_sync: Option<DateTime<Utc>> = row.get("last_sync");
        
        // Approximate sync count based on total messages / average batch size
        let total_messages = self.get_total_message_count().await?;
        let estimated_sync_count = ((total_messages as f64 / 50.0).ceil() as u32).max(1);

        Ok((last_sync, estimated_sync_count))
    }

    /// Count messages matching a query
    pub async fn count_messages(&self, query: &MessageQuery) -> Result<u64> {
        let mut sql = "SELECT COUNT(*) as count FROM messages WHERE 1=1".to_string();
        let mut query_builder = sqlx::query(&sql);

        if let Some(nomi_id) = &query.nomi_id {
            sql.push_str(" AND nomi_id = $1");
            query_builder = sqlx::query(&sql).bind(nomi_id);
        }

        if let Some(since) = &query.since_timestamp {
            let param_num = if query.nomi_id.is_some() { 2 } else { 1 };
            sql.push_str(&format!(" AND timestamp >= ${}", param_num));
            query_builder = sqlx::query(&sql);
            if let Some(nomi_id) = &query.nomi_id {
                query_builder = query_builder.bind(nomi_id);
            }
            query_builder = query_builder.bind(since);
        }

        if let Some(until) = &query.until_timestamp {
            let param_num = if query.nomi_id.is_some() && query.since_timestamp.is_some() { 3 }
                          else if query.nomi_id.is_some() || query.since_timestamp.is_some() { 2 }
                          else { 1 };
            sql.push_str(&format!(" AND timestamp <= ${}", param_num));
            query_builder = sqlx::query(&sql);
            if let Some(nomi_id) = &query.nomi_id {
                query_builder = query_builder.bind(nomi_id);
            }
            if let Some(since) = &query.since_timestamp {
                query_builder = query_builder.bind(since);
            }
            query_builder = query_builder.bind(until);
        }

        let row = query_builder
            .fetch_one(self.connection.pool())
            .await
            .context("Failed to count messages with query")?;

        Ok(row.get::<i64, _>("count") as u64)
    }

    /// Helper to convert database row to EncryptedMessage
    fn row_to_encrypted_message(&self, row: sqlx::postgres::PgRow) -> Result<EncryptedMessage> {
        Ok(EncryptedMessage {
            id: row.get("id"),
            nomi_id: row.get("nomi_id"),
            encrypted_content: row.get::<Option<String>, _>("content")
                .map(|c| crate::database::EncryptedField { data: c }),
            timestamp: row.get("timestamp"),
            sender: row.get("sender"),
            encrypted_metadata: serde_json::from_value(row.get("metadata"))
                .context("Failed to deserialize metadata")?,
        })
    }
}

/// Result of bulk insert operation
#[derive(Debug, Clone)]
pub struct BulkInsertResult {
    pub total_processed: usize,
    pub inserted_count: usize,
    pub duplicate_count: usize,
    pub failed_count: usize,
}

impl MessageQuery {
    /// Create new empty query
    pub fn new() -> Self {
        Self {
            nomi_id: None,
            since_timestamp: None,
            until_timestamp: None,
            limit: None,
            offset: None,
        }
    }

    /// Filter by nomi ID
    pub fn nomi_id(mut self, nomi_id: String) -> Self {
        self.nomi_id = Some(nomi_id);
        self
    }

    /// Filter by timestamp range
    pub fn since(mut self, timestamp: DateTime<Utc>) -> Self {
        self.since_timestamp = Some(timestamp);
        self
    }

    pub fn until(mut self, timestamp: DateTime<Utc>) -> Self {
        self.until_timestamp = Some(timestamp);
        self
    }

    /// Add pagination
    pub fn limit(mut self, limit: i64) -> Self {
        self.limit = Some(limit);
        self
    }

    pub fn offset(mut self, offset: i64) -> Self {
        self.offset = Some(offset);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, NomiConfig, GoogleDriveConfig, SyncConfig};
    use serde_json::json;
    use std::env;

    fn create_test_config() -> DatabaseConfig {
        DatabaseConfig {
            url: env::var("TEST_DATABASE_URL")
                .unwrap_or_else(|_| "postgresql://postgres:password@localhost:5432/test_nomi".to_string()),
            encryption_key: "test_encryption_key_32_bytes_long_secure".to_string(),
            ssl_mode: "prefer".to_string(),
        }
    }

    fn create_test_message(id: &str, nomi_id: &str, content: &str) -> Message {
        Message::new(
            id.to_string(),
            nomi_id.to_string(),
            Some(content.to_string()),
            chrono::Utc::now(),
            "user".to_string(),
            Some({
                let mut metadata = HashMap::new();
                metadata.insert("type".to_string(), json!("text"));
                metadata
            }),
        ).unwrap()
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_repository_creation() {
        let config = create_test_config();
        let repository = MessageRepository::new(&config).await;
        
        // Should succeed or fail gracefully if no database
        match repository {
            Ok(_) => {
                // Successfully created repository
            }
            Err(e) => {
                // Expected if no test database available
                println!("Repository creation failed (expected if no test DB): {}", e);
            }
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_message_insert_and_retrieve() {
        if env::var("TEST_DATABASE_URL").is_err() {
            return;
        }

        let config = create_test_config();
        let repository = MessageRepository::new(&config).await.unwrap();

        let message = create_test_message("test_msg_1", "nomi_123", "Hello world");
        
        // Insert message
        let inserted = repository.insert_message(&message).await.unwrap();
        assert!(inserted, "Message should be inserted");

        // Try to insert same message again (should be duplicate)
        let duplicate = repository.insert_message(&message).await.unwrap();
        assert!(!duplicate, "Duplicate message should not be inserted");

        // Retrieve message
        let retrieved = repository.get_message_by_id("test_msg_1").await.unwrap();
        assert!(retrieved.is_some(), "Message should be retrievable");

        let retrieved_msg = retrieved.unwrap();
        assert_eq!(retrieved_msg.id, message.id);
        assert_eq!(retrieved_msg.content, message.content);
        assert_eq!(retrieved_msg.nomi_id, message.nomi_id);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_bulk_insert() {
        if env::var("TEST_DATABASE_URL").is_err() {
            return;
        }

        let config = create_test_config();
        let repository = MessageRepository::new(&config).await.unwrap();

        let messages = vec![
            create_test_message("bulk_1", "nomi_123", "Message 1"),
            create_test_message("bulk_2", "nomi_123", "Message 2"),
            create_test_message("bulk_3", "nomi_124", "Message 3"),
        ];

        let result = repository.bulk_insert_messages(&messages).await.unwrap();
        assert_eq!(result.total_processed, 3);
        assert_eq!(result.inserted_count + result.duplicate_count, 3);
        assert_eq!(result.failed_count, 0);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_message_query() {
        if env::var("TEST_DATABASE_URL").is_err() {
            return;
        }

        let config = create_test_config();
        let repository = MessageRepository::new(&config).await.unwrap();

        // Query all messages for a nomi
        let query = MessageQuery::new().nomi_id("nomi_123".to_string());
        let messages = repository.get_messages(&query).await.unwrap();
        
        // Should get messages (exact count depends on previous tests)
        for message in &messages {
            assert_eq!(message.nomi_id, "nomi_123");
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_sync_state_management() {
        if env::var("TEST_DATABASE_URL").is_err() {
            return;
        }

        let config = create_test_config();
        let repository = MessageRepository::new(&config).await.unwrap();

        let sync_state = SyncState {
            nomi_id: "nomi_sync_test".to_string(),
            last_message_id: Some("last_msg_123".to_string()),
            last_sync_timestamp: chrono::Utc::now(),
            status: SyncStatus::Completed,
            message_count: 42,
        };

        // Update sync state
        repository.update_sync_state(&sync_state).await.unwrap();

        // Retrieve sync state
        let retrieved = repository.get_sync_state("nomi_sync_test").await.unwrap();
        assert!(retrieved.is_some());

        let retrieved_state = retrieved.unwrap();
        assert_eq!(retrieved_state.nomi_id, sync_state.nomi_id);
        assert_eq!(retrieved_state.last_message_id, sync_state.last_message_id);
        assert_eq!(retrieved_state.message_count, sync_state.message_count);
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_message_update_and_delete() {
        if env::var("TEST_DATABASE_URL").is_err() {
            return;
        }

        let config = create_test_config();
        let repository = MessageRepository::new(&config).await.unwrap();

        let mut message = create_test_message("update_test", "nomi_123", "Original content");
        
        // Insert message
        repository.insert_message(&message).await.unwrap();

        // Update message
        message.content = Some("Updated content".to_string());
        let updated = repository.update_message(&message).await.unwrap();
        assert!(updated, "Message should be updated");

        // Verify update
        let retrieved = repository.get_message_by_id("update_test").await.unwrap().unwrap();
        assert_eq!(retrieved.content, Some("Updated content".to_string()));

        // Delete message
        let deleted = repository.delete_message("update_test").await.unwrap();
        assert!(deleted, "Message should be deleted");

        // Verify deletion
        let not_found = repository.get_message_by_id("update_test").await.unwrap();
        assert!(not_found.is_none(), "Message should not exist after deletion");
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_message_count() {
        if env::var("TEST_DATABASE_URL").is_err() {
            return;
        }

        let config = create_test_config();
        let repository = MessageRepository::new(&config).await.unwrap();

        let count = repository.get_message_count("nomi_count_test").await.unwrap();
        assert!(count >= 0, "Message count should be non-negative");
    }

    #[test]
    fn test_message_query_builder() {
        let query = MessageQuery::new()
            .nomi_id("test_nomi".to_string())
            .limit(10)
            .offset(5);

        assert_eq!(query.nomi_id, Some("test_nomi".to_string()));
        assert_eq!(query.limit, Some(10));
        assert_eq!(query.offset, Some(5));
    }

    #[test]
    fn test_bulk_insert_result() {
        let result = BulkInsertResult {
            total_processed: 10,
            inserted_count: 8,
            duplicate_count: 2,
            failed_count: 0,
        };

        assert_eq!(result.total_processed, 10);
        assert_eq!(result.inserted_count + result.duplicate_count, 10);
    }
}
