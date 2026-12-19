# Share Feature TTL Integration Guide

## Overview
This guide explains how to integrate the share TTL expiry test (`core/tests/share_expiry.rs`) with actual backend implementation of a share feature.

## Expected Backend Requirements

For a production share system with TTL expiry, the backend should implement:

### 1. Share Data Model
```rust
pub struct Share {
    pub id: String,
    pub data: serde_json::Value,
    pub created_at: DateTime<Utc>,
    pub ttl_seconds: u64,
    pub accessed: bool,
}
```

### 2. Share Expiry Logic
```rust
impl Share {
    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        let expiry = self.created_at + Duration::seconds(self.ttl_seconds as i64);
        now >= expiry
    }
}
```

### 3. HTTP Handler Pattern
```rust
#[get("/shares/{share_id}")]
async fn get_share(
    State(state): State<Arc<AppState>>,
    Path(share_id): Path<String>,
) -> Result<impl IntoResponse, AppError> {
    let share = state.get_share(&share_id).await?;
    
    // Check expiry using system time
    if share.is_expired(Utc::now()) {
        return Err(AppError::Gone(format!("Share {} has expired", share_id)));
    }
    
    Ok(Json(share))
}
```

### 4. AppError Addition for 410 Gone
Update `core/src/errors.rs`:
```rust
#[derive(Error, Debug)]
pub enum AppError {
    // ... existing errors ...
    
    #[error("Gone: {0}")]
    Gone(String),
}

impl AppError {
    fn status_code(&self) -> StatusCode {
        match self {
            // ... existing matches ...
            Self::Gone(_) => StatusCode::GONE,
        }
    }
}
```

## Testing Strategy

### Unit Tests
Test the `is_expired()` logic with mock times:
```rust
#[test]
fn test_share_is_expired_after_ttl() {
    let created = Utc::now();
    let share = Share {
        id: "test".to_string(),
        data: json!({}),
        created_at: created,
        ttl_seconds: 3600,
        accessed: false,
    };
    
    let now_expired = created + Duration::seconds(3601);
    assert!(share.is_expired(now_expired));
}
```

### Integration Tests (This Test File)
Test the complete flow with time manipulation (see `core/tests/share_expiry.rs`)

### End-to-End Tests
Test via HTTP API:
```bash
# Create a share with short TTL
curl -X POST http://localhost:8000/shares \
  -H "Content-Type: application/json" \
  -d '{"data": {}, "ttl_seconds": 2}'

# Access immediately (should work)
curl http://localhost:8000/shares/{share_id}
# Expected: 200 OK with share data

# Wait 3 seconds
sleep 3

# Access after expiry (should return 410)
curl http://localhost:8000/shares/{share_id}
# Expected: 410 Gone
```

## Database Considerations

If using a database to store shares:

### Schema
```sql
CREATE TABLE shares (
    id VARCHAR(255) PRIMARY KEY,
    data JSONB NOT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    ttl_seconds INTEGER NOT NULL,
    accessed_at TIMESTAMP,
    created_by_user_id VARCHAR(255)
);

CREATE INDEX idx_shares_created_at ON shares(created_at);
```

### Cleanup Job
Implement periodic cleanup to remove expired shares:
```rust
pub async fn cleanup_expired_shares(pool: &PgPool) -> Result<u64, AppError> {
    let deleted = sqlx::query(
        "DELETE FROM shares WHERE created_at + (ttl_seconds || ' seconds')::interval < NOW()"
    )
    .execute(pool)
    .await?
    .rows_affected();
    
    info!("Cleaned up {} expired shares", deleted);
    Ok(deleted)
}
```

## Configuration

Add to `AppConfig`:
```rust
#[derive(Debug, Deserialize)]
struct AppConfig {
    // ... existing fields ...
    
    /// Maximum TTL for shares in seconds
    max_share_ttl_seconds: u64,
    /// Minimum TTL for shares in seconds
    min_share_ttl_seconds: u64,
    /// Interval for cleanup job in seconds
    share_cleanup_interval_secs: u64,
}

// In defaults or env validation
let max_ttl = env::var("MAX_SHARE_TTL_SECONDS")
    .ok()
    .and_then(|s| s.parse().ok())
    .unwrap_or(86400); // 24 hours default
```

## Dependency Injection for Testing

To use the mock time provider in tests with actual backend code:

```rust
#[cfg(test)]
mod tests {
    use super::*;
    
    struct TestContext {
        time_provider: Arc<MockTimeProvider>,
        share: Share,
    }
    
    impl TestContext {
        fn new() -> Self {
            let time_provider = Arc::new(MockTimeProvider::new(1000));
            let share = Share {
                id: "test".to_string(),
                created_at_secs: time_provider.now_secs(),
                ttl_secs: 3600,
                data: json!({}),
            };
            Self { time_provider, share }
        }
    }
    
    #[test]
    fn test_with_mock_time() {
        let ctx = TestContext::new();
        ctx.time_provider.advance_secs(3700);
        assert!(ctx.share.is_expired(ctx.time_provider.now_secs()));
    }
}
```

## API Response Format

Recommended response format for expired shares:
```json
{
    "type": "https://api.example.com/errors/gone",
    "title": "Gone",
    "status": 410,
    "detail": "Share 'abc123' has expired and is no longer accessible",
    "instance": "/shares/abc123"
}
```

This follows RFC 7807 "Problem Details for HTTP APIs"

## Metrics and Monitoring

Add Prometheus metrics:
```rust
lazy_static::lazy_static! {
    static ref SHARE_REQUESTS_TOTAL: IntCounterVec = IntCounterVec::new(
        Opts::new("shares_requests_total", "Total share access requests"),
        &["status"]
    ).unwrap();
    
    static ref SHARE_EXPIRY_TOTAL: IntCounterVec = IntCounterVec::new(
        Opts::new("shares_expired_total", "Total expired share accesses"),
        &["reason"]
    ).unwrap();
}

// In handler:
if share.is_expired(Utc::now()) {
    SHARE_EXPIRY_TOTAL.with_label_values(&["ttl"]).inc();
    return Err(AppError::Gone(...));
}
```

## Logging

Add appropriate logging:
```rust
debug!("Share {} accessed", share_id);

if share.is_expired(now) {
    warn!("Expired share {} accessed", share_id);
    return Err(AppError::Gone(...));
}

info!("Cleaned up {} expired shares", deleted_count);
```

## Security Considerations

1. **Rate Limiting**: Prevent brute force share enumeration
   ```rust
   .layer(middleware::from_fn(rate_limit::middleware))
   ```

2. **Access Control**: Consider share permissions
   ```rust
   if share.created_by_user_id != current_user_id {
       return Err(AppError::Unauthorized(...));
   }
   ```

3. **Short-lived Tokens**: Shares with very short TTL for sensitive data
   ```rust
   let sensitive_share_ttl = 300; // 5 minutes
   ```

4. **No Logs of Sensitive Data**: Don't log share contents
   ```rust
   debug!("Share {} accessed", share.id); // OK
   debug!("Share contents: {:?}", share.data); // NOT OK
   ```

## Related Issues and PRs

When implementing this feature:
- Reference the test: `core/tests/share_expiry.rs`
- Link acceptance criteria document: `ACCEPTANCE_CRITERIA_VERIFICATION.md`
- Consider adding to: `QUICK_INTEGRATION_GUIDE.md` once implemented

## Checklist for Implementation

- [ ] Create Share data model with TTL
- [ ] Implement expiry check logic
- [ ] Add 410 Gone error variant
- [ ] Create HTTP GET /shares/{id} endpoint
- [ ] Add database schema for shares
- [ ] Implement cleanup job for expired shares
- [ ] Add configuration options for TTL limits
- [ ] Write unit tests for expiry logic
- [ ] Run integration tests from `core/tests/share_expiry.rs`
- [ ] Add end-to-end tests via HTTP
- [ ] Add metrics and logging
- [ ] Update API documentation
- [ ] Add security review for access control
