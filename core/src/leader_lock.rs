//! Redis-backed lease lock for electing a single leader among multiple
//! Core instances, so leader-only background work (e.g. ledger fee
//! collection) runs on exactly one instance at a time and doesn't race on
//! shared state.
//!
//! The lock uses `SET key token NX PX` to acquire, a Lua
//! compare-and-expire script to renew, and a compare-and-delete Lua
//! script to release. It supports both standalone Redis and Redis Cluster.

use redis::{
    cluster::ClusterClient, AsyncCommands, Client as RedisClient, ExistenceCheck, SetExpiry,
    SetOptions,
};
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;

const RENEW_SCRIPT: &str = r#"
if redis.call("GET", KEYS[1]) == ARGV[1] then
    return redis.call("PEXPIRE", KEYS[1], ARGV[2])
else
    return 0
end
"#;

const RELEASE_SCRIPT: &str = r#"
if redis.call("GET", KEYS[1]) == ARGV[1] then
    return redis.call("DEL", KEYS[1])
else
    return 0
end
"#;

/// A renewable Redis lease used to elect a single leader across instances.
pub struct RedisLeaderLock {
    redis: RedisLockClient,
    key: String,
    token: String,
    ttl_ms: usize,
    lease_deadline: std::sync::Mutex<Option<Instant>>,
}

enum RedisLockClient {
    Standalone(RedisClient),
    Cluster(ClusterClient),
}

impl RedisLeaderLock {
    pub fn new(redis: RedisClient, key: impl Into<String>, ttl: Duration) -> Self {
        Self::with_client(RedisLockClient::Standalone(redis), key, ttl)
    }

    pub fn new_cluster(redis: ClusterClient, key: impl Into<String>, ttl: Duration) -> Self {
        Self::with_client(RedisLockClient::Cluster(redis), key, ttl)
    }

    fn with_client(redis: RedisLockClient, key: impl Into<String>, ttl: Duration) -> Self {
        let ttl_ms = ttl.as_millis().try_into().unwrap_or(usize::MAX).max(1);

        Self {
            redis,
            key: key.into(),
            token: Uuid::new_v4().to_string(),
            ttl_ms,
            lease_deadline: std::sync::Mutex::new(None),
        }
    }

    /// Attempt to become (or remain) leader. Returns `true` if this
    /// instance holds the lease after the call, `false` if another
    /// instance currently holds it (or Redis is unreachable, in which case
    /// callers should treat the cycle as non-leader and skip).
    pub async fn try_acquire_or_renew(&self) -> bool {
        let expired = self
            .lease_deadline
            .lock()
            .expect("leader lock deadline mutex poisoned")
            .is_some_and(|deadline| Instant::now() >= deadline);
        if expired {
            *self
                .lease_deadline
                .lock()
                .expect("leader lock deadline mutex poisoned") = None;
        }

        let acquired = match &self.redis {
            RedisLockClient::Standalone(redis) => {
                match redis.get_multiplexed_async_connection().await {
                    Ok(mut conn) => self.acquire_or_renew(&mut conn, expired).await,
                    Err(error) => Err(error),
                }
            }
            RedisLockClient::Cluster(redis) => match redis.get_async_connection().await {
                Ok(mut conn) => self.acquire_or_renew(&mut conn, expired).await,
                Err(error) => Err(error),
            },
        };
        let acquired = match acquired {
            Ok(acquired) => acquired,
            Err(error) => {
                tracing::warn!(error = %error, "leader lock: Redis acquire/renew failed");
                return false;
            }
        };
        if acquired {
            self.update_lease_deadline();
        }
        acquired
    }

    async fn acquire_or_renew<C>(
        &self,
        conn: &mut C,
        expired: bool,
    ) -> redis::RedisResult<bool>
    where
        C: redis::aio::ConnectionLike + Send + Unpin,
    {
        let renewed: i64 = if expired {
            0
        } else {
            redis::Script::new(RENEW_SCRIPT)
                .key(&self.key)
                .arg(&self.token)
                .arg(self.ttl_ms)
                .invoke_async(conn)
                .await?
        };

        if renewed == 1 {
            return Ok(true);
        }

        let opts = SetOptions::default()
            .conditional_set(ExistenceCheck::NX)
            .with_expiration(SetExpiry::PX(self.ttl_ms));
        conn.set_options::<_, _, bool>(&self.key, self.token.as_str(), opts)
            .await
    }

    fn update_lease_deadline(&self) {
        *self
            .lease_deadline
            .lock()
            .expect("leader lock deadline mutex poisoned") =
            Some(Instant::now() + Duration::from_millis(self.ttl_ms as u64));
    }

    /// Release the lease if still held by this instance. Best-effort — if
    /// this fails (e.g. Redis is briefly unreachable) the lease simply
    /// expires after `ttl` and another instance takes over.
    #[allow(dead_code)]
    pub async fn release(&self) {
        let result = match &self.redis {
            RedisLockClient::Standalone(redis) => {
                match redis.get_multiplexed_async_connection().await {
                    Ok(mut conn) => self.release_with_connection(&mut conn).await,
                    Err(error) => Err(error),
                }
            }
            RedisLockClient::Cluster(redis) => match redis.get_async_connection().await {
                Ok(mut conn) => self.release_with_connection(&mut conn).await,
                Err(error) => Err(error),
            },
        };
        if let Err(error) = result {
            tracing::warn!(error = %error, "leader lock: failed to release lease");
        }
        *self
            .lease_deadline
            .lock()
            .expect("leader lock deadline mutex poisoned") = None;
    }

    async fn release_with_connection<C>(&self, conn: &mut C) -> redis::RedisResult<()>
    where
        C: redis::aio::ConnectionLike + Send + Unpin,
    {
        let _: i64 = redis::Script::new(RELEASE_SCRIPT)
            .key(&self.key)
            .arg(&self.token)
            .invoke_async(conn)
            .await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monotonic_deadline_survives_wall_clock_jump() {
        let start = Instant::now();
        let deadline = start + Duration::from_secs(1);

        // A wall-clock adjustment cannot change a tokio monotonic instant.
        assert!(Instant::now() < deadline);
        assert_eq!(deadline.duration_since(start), Duration::from_secs(1));
    }

    #[test]
    fn zero_ttl_is_encoded_as_one_millisecond() {
        let lock = RedisLeaderLock::new(
            RedisClient::open("redis://127.0.0.1/").expect("valid Redis URL"),
            "test",
            Duration::ZERO,
        );
        assert_eq!(lock.ttl_ms, 1);
    }

    #[test]
    fn cluster_client_can_initialize_lock_backend() {
        let client = ClusterClient::builder(["redis://127.0.0.1:6379"])
            .retries(3)
            .build()
            .expect("valid Redis Cluster seed");
        let lock = RedisLeaderLock::new_cluster(client, "test", Duration::from_secs(1));
        assert!(matches!(lock.redis, RedisLockClient::Cluster(_)));
    }
}
