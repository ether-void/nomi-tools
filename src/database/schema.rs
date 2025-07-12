// ABOUTME: Database schema definitions and SQL generation for PostgreSQL
// ABOUTME: Provides migration system with versioning and proper table/index creation

use anyhow::Result;
use sqlx::{Pool, Postgres};

/// Database migration trait
pub trait Migration: std::fmt::Debug {
    fn version(&self) -> i32;
    fn name(&self) -> &str;
    fn up_sql(&self) -> &str;
    fn down_sql(&self) -> &str;
}

/// Migration implementation for creating the messages table
#[derive(Debug)]
pub struct CreateMessagesTable;

impl Migration for CreateMessagesTable {
    fn version(&self) -> i32 {
        1
    }

    fn name(&self) -> &str {
        "create_messages_table"
    }

    fn up_sql(&self) -> &str {
        r#"
        CREATE TABLE IF NOT EXISTS messages (
            id TEXT PRIMARY KEY,
            nomi_id TEXT NOT NULL,
            content TEXT,
            timestamp TIMESTAMPTZ,
            sender TEXT,
            metadata JSONB,
            created_at TIMESTAMPTZ DEFAULT CURRENT_TIMESTAMP,
            updated_at TIMESTAMPTZ DEFAULT CURRENT_TIMESTAMP
        );
        
        CREATE INDEX IF NOT EXISTS idx_messages_nomi_id ON messages(nomi_id);
        CREATE INDEX IF NOT EXISTS idx_messages_timestamp ON messages(timestamp);
        CREATE INDEX IF NOT EXISTS idx_messages_created_at ON messages(created_at);
        "#
    }

    fn down_sql(&self) -> &str {
        r#"
        DROP INDEX IF EXISTS idx_messages_created_at;
        DROP INDEX IF EXISTS idx_messages_timestamp;
        DROP INDEX IF EXISTS idx_messages_nomi_id;
        DROP TABLE IF EXISTS messages;
        "#
    }
}

/// Migration for creating the sync states table
#[derive(Debug)]
pub struct CreateSyncStatesTable;

impl Migration for CreateSyncStatesTable {
    fn version(&self) -> i32 {
        2
    }

    fn name(&self) -> &str {
        "create_sync_states_table"
    }

    fn up_sql(&self) -> &str {
        r#"
        CREATE TABLE IF NOT EXISTS sync_states (
            nomi_id TEXT PRIMARY KEY,
            last_message_id TEXT,
            last_sync_timestamp TIMESTAMPTZ NOT NULL,
            status TEXT NOT NULL,
            message_count BIGINT DEFAULT 0,
            created_at TIMESTAMPTZ DEFAULT CURRENT_TIMESTAMP,
            updated_at TIMESTAMPTZ DEFAULT CURRENT_TIMESTAMP
        );
        
        CREATE INDEX IF NOT EXISTS idx_sync_states_timestamp ON sync_states(last_sync_timestamp);
        CREATE INDEX IF NOT EXISTS idx_sync_states_status ON sync_states(status);
        "#
    }

    fn down_sql(&self) -> &str {
        r#"
        DROP INDEX IF EXISTS idx_sync_states_status;
        DROP INDEX IF EXISTS idx_sync_states_timestamp;
        DROP TABLE IF EXISTS sync_states;
        "#
    }
}

/// Migration for creating the migration tracking table
#[derive(Debug)]
pub struct CreateMigrationTable;

impl Migration for CreateMigrationTable {
    fn version(&self) -> i32 {
        0
    }

    fn name(&self) -> &str {
        "create_migration_table"
    }

    fn up_sql(&self) -> &str {
        r#"
        CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at TIMESTAMPTZ DEFAULT CURRENT_TIMESTAMP
        );
        "#
    }

    fn down_sql(&self) -> &str {
        "DROP TABLE IF EXISTS schema_migrations;"
    }
}

/// Schema manager for handling migrations
#[derive(Debug)]
pub struct SchemaManager {
    pool: Pool<Postgres>,
    migrations: Vec<Box<dyn Migration + Send + Sync>>,
}

impl SchemaManager {
    /// Create a new schema manager
    pub fn new(pool: Pool<Postgres>) -> Self {
        let mut migrations: Vec<Box<dyn Migration + Send + Sync>> = vec![];
        migrations.push(Box::new(CreateMigrationTable));
        migrations.push(Box::new(CreateMessagesTable));
        migrations.push(Box::new(CreateSyncStatesTable));
        
        Self { pool, migrations }
    }

    /// Run all pending migrations
    pub async fn migrate(&self) -> Result<()> {
        // First ensure the migration table exists
        self.ensure_migration_table().await?;

        // Get current migration version
        let current_version = self.get_current_version().await?;

        // Run pending migrations
        for migration in &self.migrations {
            if migration.version() > current_version {
                self.apply_migration(migration.as_ref()).await?;
            }
        }

        Ok(())
    }

    /// Rollback to a specific version
    pub async fn rollback_to(&self, target_version: i32) -> Result<()> {
        let current_version = self.get_current_version().await?;

        if target_version >= current_version {
            return Ok(()); // Nothing to rollback
        }

        // Find migrations to rollback (in reverse order)
        let mut rollback_migrations: Vec<&dyn Migration> = self
            .migrations
            .iter()
            .filter(|m| m.version() > target_version && m.version() <= current_version)
            .map(|m| m.as_ref() as &dyn Migration)
            .collect();

        rollback_migrations.sort_by(|a, b| b.version().cmp(&a.version()));

        for migration in rollback_migrations {
            self.rollback_migration(migration).await?;
        }

        Ok(())
    }

    /// Get the current migration version
    pub async fn get_current_version(&self) -> Result<i32> {
        let result = sqlx::query_scalar::<_, i32>(
            "SELECT COALESCE(MAX(version), -1) FROM schema_migrations"
        )
        .fetch_optional(&self.pool)
        .await?;

        Ok(result.unwrap_or(-1))
    }

    /// Get list of applied migrations
    pub async fn get_applied_migrations(&self) -> Result<Vec<(i32, String)>> {
        let rows = sqlx::query_as::<_, (i32, String)>(
            "SELECT version, name FROM schema_migrations ORDER BY version"
        )
        .fetch_all(&self.pool)
        .await?;

        Ok(rows)
    }

    /// Ensure the migration tracking table exists
    async fn ensure_migration_table(&self) -> Result<()> {
        let migration_table_migration = CreateMigrationTable;
        
        // Check if migration table exists
        let table_exists = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
                SELECT FROM information_schema.tables 
                WHERE table_schema = 'public' 
                AND table_name = 'schema_migrations'
            )"
        )
        .fetch_one(&self.pool)
        .await?;

        if !table_exists {
            sqlx::query(migration_table_migration.up_sql())
                .execute(&self.pool)
                .await?;
        }

        Ok(())
    }

    /// Apply a single migration
    async fn apply_migration(&self, migration: &dyn Migration) -> Result<()> {
        let mut tx = self.pool.begin().await?;

        // Split SQL into individual statements and execute each one
        let sql_statements = self.split_sql_statements(migration.up_sql());
        for statement in sql_statements {
            if !statement.trim().is_empty() {
                sqlx::query(&statement)
                    .execute(&mut *tx)
                    .await?;
            }
        }

        // Record the migration as applied
        sqlx::query(
            "INSERT INTO schema_migrations (version, name) VALUES ($1, $2)"
        )
        .bind(migration.version())
        .bind(migration.name())
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(())
    }

    /// Rollback a single migration
    async fn rollback_migration(&self, migration: &dyn Migration) -> Result<()> {
        let mut tx = self.pool.begin().await?;

        // Split SQL into individual statements and execute each one
        let sql_statements = self.split_sql_statements(migration.down_sql());
        for statement in sql_statements {
            if !statement.trim().is_empty() {
                sqlx::query(&statement)
                    .execute(&mut *tx)
                    .await?;
            }
        }

        // Remove the migration record
        sqlx::query("DELETE FROM schema_migrations WHERE version = $1")
            .bind(migration.version())
            .execute(&mut *tx)
            .await?;

        tx.commit().await?;
        Ok(())
    }

    /// Split SQL string into individual statements
    fn split_sql_statements(&self, sql: &str) -> Vec<String> {
        sql.split(';')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }

    /// Validate schema integrity
    pub async fn validate_schema(&self) -> Result<bool> {
        // Check if messages table exists with correct structure
        let table_exists = sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (
                SELECT FROM information_schema.tables 
                WHERE table_schema = 'public' 
                AND table_name = 'messages'
            )"
        )
        .fetch_one(&self.pool)
        .await?;

        if !table_exists {
            return Ok(false);
        }

        // Check required indexes exist
        let required_indexes = vec![
            "idx_messages_nomi_id",
            "idx_messages_timestamp", 
            "idx_messages_created_at"
        ];

        for index_name in required_indexes {
            let index_exists = sqlx::query_scalar::<_, bool>(
                "SELECT EXISTS (
                    SELECT FROM pg_indexes 
                    WHERE tablename = 'messages' 
                    AND indexname = $1
                )"
            )
            .bind(index_name)
            .fetch_one(&self.pool)
            .await?;

            if !index_exists {
                return Ok(false);
            }
        }

        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::{PgPool, Row};
    use std::env;

    async fn setup_test_db() -> Option<PgPool> {
        let database_url = env::var("TEST_DATABASE_URL")
            .unwrap_or_else(|_| "postgresql://postgres:password@localhost:5432/test_nomi".to_string());
        
        PgPool::connect(&database_url).await.ok()
    }

    async fn cleanup_test_db(pool: &PgPool) {
        // Clean up test data
        let _ = sqlx::query("DROP TABLE IF EXISTS messages CASCADE").execute(pool).await;
        let _ = sqlx::query("DROP TABLE IF EXISTS schema_migrations CASCADE").execute(pool).await;
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_create_migration_table() {
        let pool = setup_test_db().await;
        if let Some(pool) = pool {
            cleanup_test_db(&pool).await;

            let migration = CreateMigrationTable;
            assert_eq!(migration.version(), 0);
            assert_eq!(migration.name(), "create_migration_table");
            assert!(migration.up_sql().contains("CREATE TABLE"));
            assert!(migration.down_sql().contains("DROP TABLE"));

            cleanup_test_db(&pool).await;
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_create_messages_table() {
        let pool = setup_test_db().await;
        if let Some(pool) = pool {
            cleanup_test_db(&pool).await;

            let migration = CreateMessagesTable;
            assert_eq!(migration.version(), 1);
            assert_eq!(migration.name(), "create_messages_table");
            
            let up_sql = migration.up_sql();
            assert!(up_sql.contains("CREATE TABLE"));
            assert!(up_sql.contains("messages"));
            assert!(up_sql.contains("id TEXT PRIMARY KEY"));
            assert!(up_sql.contains("CREATE INDEX"));
            
            let down_sql = migration.down_sql();
            assert!(down_sql.contains("DROP TABLE"));
            assert!(down_sql.contains("DROP INDEX"));

            cleanup_test_db(&pool).await;
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_schema_manager_creation() {
        let pool = setup_test_db().await;
        if let Some(pool) = pool {
            cleanup_test_db(&pool).await;

            let schema_manager = SchemaManager::new(pool.clone());
            assert_eq!(schema_manager.migrations.len(), 2);

            cleanup_test_db(&pool).await;
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_migration_system() {
        let pool = setup_test_db().await;
        if let Some(pool) = pool {
            cleanup_test_db(&pool).await;

            let schema_manager = SchemaManager::new(pool.clone());

            // Initially no migrations applied
            let initial_version = schema_manager.get_current_version().await.unwrap();
            assert_eq!(initial_version, -1);

            // Run migrations
            schema_manager.migrate().await.unwrap();

            // Check migration was applied
            let current_version = schema_manager.get_current_version().await.unwrap();
            assert_eq!(current_version, 1);

            // Check applied migrations list
            let applied = schema_manager.get_applied_migrations().await.unwrap();
            assert_eq!(applied.len(), 2);
            assert_eq!(applied[0].0, 0); // migration table
            assert_eq!(applied[1].0, 1); // messages table

            cleanup_test_db(&pool).await;
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_schema_validation() {
        let pool = setup_test_db().await;
        if let Some(pool) = pool {
            cleanup_test_db(&pool).await;

            let schema_manager = SchemaManager::new(pool.clone());

            // Schema should be invalid before migration
            let valid_before = schema_manager.validate_schema().await.unwrap();
            assert!(!valid_before);

            // Run migrations
            schema_manager.migrate().await.unwrap();

            // Schema should be valid after migration
            let valid_after = schema_manager.validate_schema().await.unwrap();
            assert!(valid_after);

            cleanup_test_db(&pool).await;
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_migration_rollback() {
        let pool = setup_test_db().await;
        if let Some(pool) = pool {
            cleanup_test_db(&pool).await;

            let schema_manager = SchemaManager::new(pool.clone());

            // Run migrations
            schema_manager.migrate().await.unwrap();
            let version_after_migrate = schema_manager.get_current_version().await.unwrap();
            assert_eq!(version_after_migrate, 1);

            // Rollback to version 0
            schema_manager.rollback_to(0).await.unwrap();
            let version_after_rollback = schema_manager.get_current_version().await.unwrap();
            assert_eq!(version_after_rollback, 0);

            // Messages table should not exist
            let valid_after_rollback = schema_manager.validate_schema().await.unwrap();
            assert!(!valid_after_rollback);

            cleanup_test_db(&pool).await;
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_table_structure() {
        let pool = setup_test_db().await;
        if let Some(pool) = pool {
            cleanup_test_db(&pool).await;

            let schema_manager = SchemaManager::new(pool.clone());
            schema_manager.migrate().await.unwrap();

            // Test table columns exist
            let columns = sqlx::query(
                "SELECT column_name, data_type, is_nullable 
                 FROM information_schema.columns 
                 WHERE table_name = 'messages' 
                 ORDER BY ordinal_position"
            )
            .fetch_all(&pool)
            .await
            .unwrap();

            assert!(columns.len() >= 8);

            // Check specific columns
            let column_names: Vec<String> = columns.iter()
                .map(|row| row.get::<String, _>("column_name"))
                .collect();

            assert!(column_names.contains(&"id".to_string()));
            assert!(column_names.contains(&"nomi_id".to_string()));
            assert!(column_names.contains(&"content".to_string()));
            assert!(column_names.contains(&"timestamp".to_string()));
            assert!(column_names.contains(&"sender".to_string()));
            assert!(column_names.contains(&"metadata".to_string()));
            assert!(column_names.contains(&"created_at".to_string()));
            assert!(column_names.contains(&"updated_at".to_string()));

            cleanup_test_db(&pool).await;
        }
    }

    #[tokio::test]
    #[serial_test::serial]
    async fn test_indexes_created() {
        let pool = setup_test_db().await;
        if let Some(pool) = pool {
            cleanup_test_db(&pool).await;

            let schema_manager = SchemaManager::new(pool.clone());
            schema_manager.migrate().await.unwrap();

            // Check indexes were created
            let indexes = sqlx::query(
                "SELECT indexname FROM pg_indexes WHERE tablename = 'messages'"
            )
            .fetch_all(&pool)
            .await
            .unwrap();

            let index_names: Vec<String> = indexes.iter()
                .map(|row| row.get::<String, _>("indexname"))
                .collect();

            assert!(index_names.contains(&"idx_messages_nomi_id".to_string()));
            assert!(index_names.contains(&"idx_messages_timestamp".to_string()));
            assert!(index_names.contains(&"idx_messages_created_at".to_string()));

            cleanup_test_db(&pool).await;
        }
    }
}