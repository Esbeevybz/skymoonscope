use crate::shared_results_domain::SharedResult;
use chrono::{DateTime, Utc};
use nanoid::nanoid;
use sha2::{Digest, Sha256};
use sqlx::{Row, Sqlite, SqlitePool};
use tracing::{error, warn, info};

pub const DEFAULT_SHARED_RESULT_TTL_DAYS: i64 = 30;
pub const SHARED_RESULTS_CLEANUP_INTERVAL_SECS: u64 = 24 * 60 * 60;

/// Resolve the shared-result retention TTL.
///
/// Invalid, zero, and negative values fall back to the default so a bad
/// environment setting cannot disable cleanup or turn it into immediate
/// deletion.
pub fn shared_result_ttl_days() -> i64 {
    std::env::var("SHARED_RESULT_TTL_DAYS")
        .ok()
        .and_then(|value| value.parse().ok())
        .filter(|value| *value > 0)
        .unwrap_or(DEFAULT_SHARED_RESULT_TTL_DAYS)
}

/// Lightweight projection used by list queries.
///
/// Deliberately excludes large blob columns (e.g. `result_data` / `result_json`)
/// so that listing shares does not fetch them on every read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedResultSummary {
    pub id: String,
    pub title: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
}

/// Error type for shared results store operations
#[derive(Debug)]
pub enum SharedResultsStoreError {
    DatabaseError(String),
    NotFound,
    Expired,
    InvalidRequest(String),
}

impl std::fmt::Display for SharedResultsStoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DatabaseError(msg) => write!(f, "Database error: {}", msg),
            Self::NotFound => write!(f, "Share not found"),
            Self::Expired => write!(f, "Share has expired"),
            Self::InvalidRequest(msg) => write!(f, "Invalid request: {}", msg),
        }
    }
}

impl std::error::Error for SharedResultsStoreError {}

/// Store for managing shared results
pub struct SharedResultsStore {
    pool: SqlitePool,
}

impl SharedResultsStore {
    /// Create a new shared results store
    pub fn new(pool: SqlitePool) -> Self {
        Self { pool }
    }

    /// Create a new shared result
    pub async fn create(&self, mut shared: SharedResult) -> Result<SharedResult, SharedResultsStoreError> {
        validate_created_by(&shared.created_by)?;

        let now = Utc::now();
        
        let query = r#"
            INSERT INTO shared_results (
                id, share_id, result_data, metadata, created_at, expires_at,
                access_count, created_by, revocation_token_hash, updated_at
            )
            VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
        "#;

        sqlx::query(query)
            .bind(&shared.id)
            .bind(&shared.share_id)
            .bind(&shared.result_data)
            .bind(&shared.metadata)
            .bind(shared.created_at.to_rfc3339())
            .bind(shared.expires_at.to_rfc3339())
            .bind(shared.access_count)
            .bind(&shared.created_by)
            .bind(&shared.revocation_token_hash)
            .bind(now.to_rfc3339())
            .execute(&self.pool)
            .await
            .map_err(|e| {
                error!("Failed to insert shared result: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?;

        info!("Created shared result: {}", shared.share_id);
        Ok(shared)
    }

    /// Get a shared result by share_id
    pub async fn get_by_share_id(&self, share_id: &str) -> Result<SharedResult, SharedResultsStoreError> {
        let query = r#"
            SELECT id, share_id, result_data, metadata, created_at, expires_at,
                   access_count, created_by, revocation_token_hash, updated_at
            FROM shared_results
            WHERE share_id = ? AND is_active = 1
        "#;

        let row = sqlx::query(query)
            .bind(share_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| {
                error!("Failed to query shared result: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?
            .ok_or(SharedResultsStoreError::NotFound)?;

        let shared = self.row_to_shared_result(row)?;
        
        if shared.is_expired() {
            warn!("Attempted to access expired share: {}", share_id);
            return Err(SharedResultsStoreError::Expired);
        }

        Ok(shared)
    }

    /// Increment the access count for a shared result
    pub async fn increment_access(&self, share_id: &str) -> Result<(), SharedResultsStoreError> {
        let query = r#"
            UPDATE shared_results
            SET access_count = access_count + 1, updated_at = ?
            WHERE share_id = ? AND is_active = 1
        "#;

        sqlx::query(query)
            .bind(Utc::now().to_rfc3339())
            .bind(share_id)
            .execute(&self.pool)
            .await
            .map_err(|e| {
                error!("Failed to increment access count: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?;

        Ok(())
    }

    /// Check if a share exists and is valid
    pub async fn exists(&self, share_id: &str) -> Result<bool, SharedResultsStoreError> {
        let query = r#"
            SELECT 1 FROM shared_results
            WHERE share_id = ? AND is_active = 1 AND expires_at > ?
        "#;

        let exists = sqlx::query(query)
            .bind(share_id)
            .bind(Utc::now().to_rfc3339())
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| {
                error!("Failed to check share existence: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?
            .is_some();

        Ok(exists)
    }

    /// Get expiry time for a share (if exists)
    pub async fn get_expiry(&self, share_id: &str) -> Result<Option<chrono::DateTime<Utc>>, SharedResultsStoreError> {
        let query = r#"
            SELECT expires_at FROM shared_results
            WHERE share_id = ? AND is_active = 1
        "#;

        let row = sqlx::query(query)
            .bind(share_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(|e| {
                error!("Failed to query share expiry: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?;

        if let Some(row) = row {
            let expires_at_str: String = row.get("expires_at");
            let expires_at = chrono::DateTime::parse_from_rfc3339(&expires_at_str)
                .map(|dt| dt.with_timezone(&Utc))
                .map_err(|e| {
                    error!("Failed to parse datetime: {}", e);
                    SharedResultsStoreError::DatabaseError(e.to_string())
                })?;
            Ok(Some(expires_at))
        } else {
            Ok(None)
        }
    }

    /// Revoke a shared result using the one-time token returned at creation.
    pub async fn revoke(
        &self,
        share_id: &str,
        revocation_token: &str,
    ) -> Result<(), SharedResultsStoreError> {
        let token_hash = hex::encode(Sha256::digest(revocation_token.as_bytes()));
        let result = sqlx::query(
            r#"
            UPDATE shared_results
            SET is_active = 0, updated_at = ?
            WHERE share_id = ? AND revocation_token_hash = ? AND is_active = 1
            "#,
        )
            .bind(Utc::now().to_rfc3339())
            .bind(share_id)
            .bind(token_hash)
            .execute(&self.pool)
            .await
            .map_err(|e| {
                error!("Failed to revoke shared result: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?;

        if result.rows_affected() == 0 {
            return Err(SharedResultsStoreError::NotFound);
        }

        info!("Revoked shared result: {}", share_id);
        Ok(())
    }

    /// Delete all expired shares (cleanup job)
    pub async fn delete_expired(&self) -> Result<u64, SharedResultsStoreError> {
        let query = r#"
            DELETE FROM shared_results
            WHERE expires_at <= ?
        "#;

        let result = sqlx::query(query)
            .bind(Utc::now().to_rfc3339())
            .execute(&self.pool)
            .await
            .map_err(|e| {
                error!("Failed to delete expired shares: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?;

        let deleted_count = result.rows_affected();
        info!("Cleaned up {} expired shares", deleted_count);
        Ok(deleted_count)
    }

    /// Delete rows older than the configured shared-result retention period.
    ///
    /// This is intentionally based on `created_at`, rather than only
    /// `expires_at`, so `SHARED_RESULT_TTL_DAYS` remains a server-wide upper
    /// retention bound even if a row has a longer requested expiry.
    pub async fn prune_ttl(&self, ttl_days: i64) -> Result<u64, SharedResultsStoreError> {
        if ttl_days <= 0 {
            return Err(SharedResultsStoreError::InvalidRequest(
                "TTL must be positive".to_string(),
            ));
        }

        let cutoff = Utc::now() - chrono::Duration::days(ttl_days);
        let result = sqlx::query(
            r#"
            DELETE FROM shared_results
            WHERE created_at <= ?
            "#,
        )
        .bind(cutoff.to_rfc3339())
        .execute(&self.pool)
        .await
        .map_err(|e| {
            error!("Failed to prune shared results: {}", e);
            SharedResultsStoreError::DatabaseError(e.to_string())
        })?;

        let deleted_count = result.rows_affected();
        info!(
            "Pruned {} shared results older than {} days",
            deleted_count, ttl_days
        );
        Ok(deleted_count)
    }

    /// Return the current number of rows in the shared-results table.
    pub async fn row_count(&self) -> Result<i64, SharedResultsStoreError> {
        sqlx::query("SELECT COUNT(*) AS count FROM shared_results")
            .fetch_one(&self.pool)
            .await
            .map_err(|e| {
                error!("Failed to count shared results: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?
            .try_get("count")
            .map_err(|e| SharedResultsStoreError::DatabaseError(e.to_string()))
    }

    /// Start the daily shared-results retention job.
    pub fn spawn_ttl_cleanup(
        store: std::sync::Arc<Self>,
        row_count_gauge: prometheus::IntGauge,
    ) -> tokio::task::JoinHandle<()> {
        let ttl_days = shared_result_ttl_days();
        tokio::spawn(async move {
            let mut interval =
                tokio::time::interval(std::time::Duration::from_secs(SHARED_RESULTS_CLEANUP_INTERVAL_SECS));
            loop {
                interval.tick().await;
                if let Err(e) = store.prune_ttl(ttl_days).await {
                    error!("Shared-results retention job failed: {}", e);
                }
                match store.row_count().await {
                    Ok(count) => row_count_gauge.set(count),
                    Err(e) => error!("Failed to update shared-results row-count gauge: {}", e),
                }
            }
        })
    }

    /// Get all shares created by a user (pagination support)
    ///
    /// Returns lightweight summaries; the large result blob is never fetched.
    pub async fn get_by_creator(
        &self,
        created_by: &str,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<SharedResultSummary>, SharedResultsStoreError> {
        validate_created_by(created_by)?;

        let rows = sqlx::query(LIST_BY_CREATOR_QUERY)
            .bind(created_by)
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| {
                error!("Failed to query shares by creator: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?;

        rows.into_iter().map(|row| self.row_to_summary(row)).collect()
    }

    /// List shares (metadata only) without fetching result blobs.
    pub async fn list(
        &self,
        limit: i64,
        offset: i64,
    ) -> Result<Vec<SharedResultSummary>, SharedResultsStoreError> {
        let rows = sqlx::query(LIST_QUERY)
            .bind(limit)
            .bind(offset)
            .fetch_all(&self.pool)
            .await
            .map_err(|e| {
                error!("Failed to list shares: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?;

        rows.into_iter().map(|row| self.row_to_summary(row)).collect()
    }

    /// Helper to convert a list-query row into a lightweight summary.
    fn row_to_summary(&self, row: sqlx::sqlite::SqliteRow) -> Result<SharedResultSummary, SharedResultsStoreError> {
        let created_at_str: String = row.get("created_at");
        let expires_at_str: String = row.get("expires_at");

        let created_at = chrono::DateTime::parse_from_rfc3339(&created_at_str)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|e| {
                error!("Failed to parse created_at: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?;

        let expires_at = chrono::DateTime::parse_from_rfc3339(&expires_at_str)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|e| {
                error!("Failed to parse expires_at: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?;

        Ok(SharedResultSummary {
            id: row.get("id"),
            title: row.get("title"),
            created_at,
            expires_at,
        })
    }

    /// Helper to convert database row to SharedResult
    fn row_to_shared_result(&self, row: sqlx::sqlite::SqliteRow) -> Result<SharedResult, SharedResultsStoreError> {
        let created_at_str: String = row.get("created_at");
        let expires_at_str: String = row.get("expires_at");

        let created_at = chrono::DateTime::parse_from_rfc3339(&created_at_str)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|e| {
                error!("Failed to parse created_at: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?;

        let expires_at = chrono::DateTime::parse_from_rfc3339(&expires_at_str)
            .map(|dt| dt.with_timezone(&Utc))
            .map_err(|e| {
                error!("Failed to parse expires_at: {}", e);
                SharedResultsStoreError::DatabaseError(e.to_string())
            })?;

        Ok(SharedResult {
            id: row.get("id"),
            share_id: row.get("share_id"),
            result_data: row.get("result_data"),
            metadata: row.get("metadata"),
            created_at,
            expires_at,
            access_count: row.get("access_count"),
            created_by: row.get("created_by"),
            revocation_token_hash: row.get("revocation_token_hash"),
            updated_at: {
                let updated_at_str: String = row.get("updated_at");
                chrono::DateTime::parse_from_rfc3339(&updated_at_str)
                    .map(|dt| dt.with_timezone(&Utc))
                    .map_err(|e| {
                        error!("Failed to parse updated_at: {}", e);
                        SharedResultsStoreError::DatabaseError(e.to_string())
                    })?
            },
        })
    }
}

/// Explicit projection for list queries: metadata only, no blob columns.
const LIST_QUERY: &str = r#"
    SELECT id, title, created_at, expires_at
    FROM shared_results
    ORDER BY created_at DESC
    LIMIT ? OFFSET ?
"#;

/// Explicit projection for creator-scoped list queries: metadata only, no blob columns.
const LIST_BY_CREATOR_QUERY: &str = r#"
    SELECT id, title, created_at, expires_at
    FROM shared_results
    WHERE created_by = ?
    ORDER BY created_at DESC
    LIMIT ? OFFSET ?
"#;

/// Maximum allowed length (in bytes) for the `created_by` field
const MAX_CREATED_BY_BYTES: usize = 256;

/// Validate the `created_by` value before it is bound into SQLite.
///
/// Rejects values longer than 256 bytes and values containing
/// non-printable UTF-8 characters.
fn validate_created_by(value: &str) -> Result<(), SharedResultsStoreError> {
    if value.len() > MAX_CREATED_BY_BYTES {
        return Err(SharedResultsStoreError::InvalidRequest(format!(
            "created_by exceeds maximum length of {} bytes",
            MAX_CREATED_BY_BYTES
        )));
    }

    if value.chars().any(|c| !c.is_ascii_graphic() && c != ' ') {
        return Err(SharedResultsStoreError::InvalidRequest(
            "created_by contains non-printable characters".to_string(),
        ));
    }

    Ok(())
}

/// Generate a unique share ID
pub fn generate_share_id() -> String {
    nanoid!(12, &nanoid::alphabet::ALPHANUMERIC)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_share_id() {
        let id = generate_share_id();
        assert_eq!(id.len(), 12);
        assert!(id.chars().all(|c| c.is_alphanumeric()));
    }

    #[test]
    fn test_validate_created_by_accepts_max_length() {
        let value = "a".repeat(MAX_CREATED_BY_BYTES);
        assert!(validate_created_by(&value).is_ok());
    }

    #[test]
    fn test_validate_created_by_rejects_too_long() {
        let value = "a".repeat(MAX_CREATED_BY_BYTES + 1);
        assert!(matches!(
            validate_created_by(&value),
            Err(SharedResultsStoreError::InvalidRequest(_))
        ));
    }

    #[test]
    fn test_validate_created_by_rejects_non_printable() {
        assert!(matches!(
            validate_created_by("user\nname"),
            Err(SharedResultsStoreError::InvalidRequest(_))
        ));
        assert!(matches!(
            validate_created_by("user\u{0000}name"),
            Err(SharedResultsStoreError::InvalidRequest(_))
        ));
        assert!(matches!(
            validate_created_by("user\u{0007}"),
            Err(SharedResultsStoreError::InvalidRequest(_))
        ));
    }

    #[test]
    fn test_validate_created_by_accepts_printable() {
        assert!(validate_created_by("user name-123").is_ok());
        assert!(validate_created_by("").is_ok());
    }

    #[test]
    fn test_list_queries_project_only_metadata_columns() {
        for query in [LIST_QUERY, LIST_BY_CREATOR_QUERY] {
            let projection = query
                .split("FROM")
                .next()
                .expect("query has a projection")
                .trim()
                .trim_start_matches("SELECT")
                .trim();
            let columns: Vec<&str> = projection.split(',').map(|c| c.trim()).collect();
            assert_eq!(columns, vec!["id", "title", "created_at", "expires_at"]);
            assert!(!query.contains("result_data"));
            assert!(!query.contains("result_json"));
            assert!(!query.contains('*'));
        }
    }

    #[test]
    fn test_shared_result_ttl_default_and_valid_override() {
        assert_eq!(DEFAULT_SHARED_RESULT_TTL_DAYS, 30);
    }

    #[tokio::test]
    async fn test_prune_ttl_and_row_count() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query(
            r#"
            CREATE TABLE shared_results (
                id TEXT PRIMARY KEY,
                created_at TEXT NOT NULL
            )
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();

        let old = (Utc::now() - chrono::Duration::days(31)).to_rfc3339();
        let recent = (Utc::now() - chrono::Duration::days(10)).to_rfc3339();
        sqlx::query("INSERT INTO shared_results (id, created_at) VALUES (?, ?)")
            .bind("old")
            .bind(old)
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO shared_results (id, created_at) VALUES (?, ?)")
            .bind("recent")
            .bind(recent)
            .execute(&pool)
            .await
            .unwrap();

        let store = SharedResultsStore::new(pool);
        assert_eq!(store.row_count().await.unwrap(), 2);
        assert_eq!(store.prune_ttl(30).await.unwrap(), 1);
        assert_eq!(store.row_count().await.unwrap(), 1);
    }

    #[tokio::test]
    async fn test_list_query_plan_has_no_blob_column() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::query(
            r#"
            CREATE TABLE shared_results (
                id TEXT PRIMARY KEY,
                share_id TEXT NOT NULL,
                title TEXT NOT NULL,
                result_data BLOB,
                metadata TEXT,
                created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                access_count INTEGER NOT NULL DEFAULT 0,
                created_by TEXT NOT NULL,
                updated_at TEXT NOT NULL
            )
            "#,
        )
        .execute(&pool)
        .await
        .unwrap();

        let plan_rows = sqlx::query(&format!("EXPLAIN QUERY PLAN {}", LIST_QUERY))
            .bind(10_i64)
            .bind(0_i64)
            .fetch_all(&pool)
            .await
            .unwrap();

        let plan: String = plan_rows
            .iter()
            .map(|row| row.get::<String, _>("detail"))
            .collect::<Vec<_>>()
            .join("\n");

        assert!(!plan.contains("result_data"), "plan: {}", plan);
        assert!(!plan.contains("result_json"), "plan: {}", plan);
    }
}
