//! Cooperative throttling driven by rate-limit response headers.

use reqwest::header::HeaderMap;
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[derive(Clone)]
pub struct RpcThrottle {
    methods: Arc<Mutex<HashMap<String, Arc<MethodThrottle>>>>,
}

impl Default for RpcThrottle {
    fn default() -> Self {
        Self {
            methods: Arc::new(Mutex::new(HashMap::new())),
        }
    }
}

struct MethodThrottle {
    interval: Duration,
    state: Mutex<ThrottleState>,
}

struct ThrottleState {
    next_permit: tokio::time::Instant,
    blocked_until: tokio::time::Instant,
}

impl MethodThrottle {
    fn new(method: &str) -> Self {
        let default_rate = if method.eq_ignore_ascii_case("simulateTransaction") {
            1
        } else {
            10
        };
        let env_name = format!(
            "RPC_RATE_{}_PER_SEC",
            method
                .chars()
                .filter(|character| character.is_ascii_alphanumeric())
                .map(|character| character.to_ascii_uppercase())
                .collect::<String>()
        );
        let rate = match std::env::var(&env_name) {
            Ok(value) => match value.parse::<u64>() {
                Ok(rate) if rate > 0 => rate,
                _ => {
                    tracing::warn!(
                        variable = %env_name,
                        value = %value,
                        "Invalid RPC per-method rate; using the default"
                    );
                    default_rate
                }
            },
            Err(_) => default_rate,
        };
        let interval = Duration::from_nanos((1_000_000_000 / rate).max(1));
        let now = tokio::time::Instant::now();
        Self {
            interval,
            state: Mutex::new(ThrottleState {
                next_permit: now,
                blocked_until: now,
            }),
        }
    }
}

impl RpcThrottle {
    fn method(&self, method: &str) -> Arc<MethodThrottle> {
        let mut methods = self
            .methods
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Arc::clone(
            methods
                .entry(method.to_string())
                .or_insert_with(|| Arc::new(MethodThrottle::new(method))),
        )
    }

    /// Wait for this RPC method's independent rate-limit bucket.
    pub async fn wait(&self, method: &str) {
        let throttle = self.method(method);
        let permit_at = {
            let now = tokio::time::Instant::now();
            let mut state = throttle
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let permit_at = state.next_permit.max(state.blocked_until).max(now);
            state.next_permit = permit_at + throttle.interval;
            permit_at
        };
        tokio::time::sleep_until(permit_at).await;
    }

    /// Update this method's blocked window from standard RPC response headers.
    pub async fn observe(&self, method: &str, headers: &HeaderMap) -> Option<Duration> {
        let delay = retry_delay(headers, SystemTime::now())?;
        let throttle = self.method(method);
        let new_deadline = tokio::time::Instant::now() + delay;
        let mut state = throttle
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        state.blocked_until = state.blocked_until.max(new_deadline);
        Some(delay)
    }

    /// Returns the current blocked-until deadline as Unix milliseconds, or 0 if none.
    pub fn deadline_ms(&self) -> u64 {
        let throttle = self.method("");
        let state = throttle
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = tokio::time::Instant::now();
        let remaining = state.blocked_until.saturating_duration_since(now);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        now_ms.saturating_add(remaining.as_millis() as u64)
    }

    /// Returns the remaining seconds until the current retry window elapses,
    /// clamped to be non-negative. Suitable for a `Retry-After` header value.
    pub fn retry_after_seconds(&self) -> u64 {
        retry_after_seconds_from_deadline(self.deadline_ms(), SystemTime::now())
    }
}

pub fn retry_delay(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    if let Some(seconds) = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.trim().parse::<u64>().ok())
    {
        return Some(Duration::from_secs(seconds));
    }

    let reset = headers
        .get("x-ratelimit-reset")?
        .to_str()
        .ok()?
        .trim()
        .parse::<u64>()
        .ok()?;
    let now = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
    Some(Duration::from_secs(reset.saturating_sub(now)))
}

/// Compute the number of whole seconds until the rate-limit window resets,
/// suitable for use as the value of a `Retry-After` response header.
///
/// Uses `Retry-After` when present, otherwise falls back to
/// `x-ratelimit-reset`. The result is clamped to be non-negative.
pub fn retry_after_seconds(headers: &HeaderMap, now: SystemTime) -> u64 {
    retry_delay(headers, now)
        .map(|delay| delay.as_secs())
        .unwrap_or(0)
}

/// Compute the remaining seconds until the rate-limit window resets from the
/// throttle's current deadline, clamped to be non-negative.
pub fn retry_after_seconds_from_deadline(deadline_ms: u64, now: SystemTime) -> u64 {
    if deadline_ms == 0 {
        return 0;
    }
    let now_ms = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64;
    let remaining_ms = deadline_ms.saturating_sub(now_ms);
    // Round up so clients never retry before the window actually resets.
    remaining_ms.div_ceil(1000)
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::{HeaderValue, RETRY_AFTER};

    #[test]
    fn retry_after_takes_precedence() {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("7"));
        headers.insert("x-ratelimit-reset", HeaderValue::from_static("999999"));
        assert_eq!(
            retry_delay(&headers, UNIX_EPOCH),
            Some(Duration::from_secs(7))
        );
    }

    #[test]
    fn parses_unix_reset_and_clamps_past_deadlines() {
        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-reset", HeaderValue::from_static("110"));
        assert_eq!(
            retry_delay(&headers, UNIX_EPOCH + Duration::from_secs(100)),
            Some(Duration::from_secs(10))
        );
        assert_eq!(
            retry_delay(&headers, UNIX_EPOCH + Duration::from_secs(120)),
            Some(Duration::ZERO)
        );
    }

    #[test]
    fn ignores_invalid_or_missing_headers() {
        assert_eq!(retry_delay(&HeaderMap::new(), UNIX_EPOCH), None);
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("tomorrow"));
        assert_eq!(retry_delay(&headers, UNIX_EPOCH), None);
    }

    #[tokio::test]
    async fn observe_updates_only_the_matching_method_deadline() {
        let throttle = RpcThrottle::default();
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("2"));

        let delay = throttle.observe("simulateTransaction", &headers).await;
        assert_eq!(delay, Some(Duration::from_secs(2)));
        assert!(tokio::time::timeout(
            Duration::from_millis(100),
            throttle.wait("getLedgerEntries")
        )
        .await
        .is_ok());
    }

    #[tokio::test]
    async fn observe_keeps_later_deadline() {
        let throttle = RpcThrottle::default();
        let mut headers_long = HeaderMap::new();
        headers_long.insert(RETRY_AFTER, HeaderValue::from_static("10"));
        throttle.observe("simulateTransaction", &headers_long).await;

        let mut headers_short = HeaderMap::new();
        headers_short.insert(RETRY_AFTER, HeaderValue::from_static("2"));
        throttle
            .observe("simulateTransaction", &headers_short)
            .await;

        assert!(tokio::time::timeout(
            Duration::from_millis(100),
            throttle.wait("simulateTransaction")
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn wait_returns_immediately_when_no_deadline() {
        let throttle = RpcThrottle::default();
        assert!(tokio::time::timeout(
            Duration::from_millis(100),
            throttle.wait("getLedgerEntries")
        )
        .await
        .is_ok());
    }

    #[test]
    fn retry_after_seconds_from_headers() {
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("7"));
        assert_eq!(retry_after_seconds(&headers, UNIX_EPOCH), 7);

        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-reset", HeaderValue::from_static("110"));
        assert_eq!(
            retry_after_seconds(&headers, UNIX_EPOCH + Duration::from_secs(100)),
            10
        );
        assert_eq!(
            retry_after_seconds(&headers, UNIX_EPOCH + Duration::from_secs(120)),
            0
        );
        assert_eq!(retry_after_seconds(&HeaderMap::new(), UNIX_EPOCH), 0);
    }

    #[test]
    fn retry_after_seconds_from_deadline_clamps_and_rounds_up() {
        assert_eq!(retry_after_seconds_from_deadline(0, UNIX_EPOCH), 0);
        assert_eq!(
            retry_after_seconds_from_deadline(1_500, UNIX_EPOCH),
            2
        );
        assert_eq!(
            retry_after_seconds_from_deadline(1_000, UNIX_EPOCH + Duration::from_secs(5)),
            0
        );
    }

    #[tokio::test]
    async fn throttle_exposes_retry_after_seconds() {
        let throttle = RpcThrottle::default();
        assert_eq!(throttle.retry_after_seconds(), 0);

        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("3"));
        throttle.observe("simulateTransaction", &headers).await;
        assert!(throttle.retry_after_seconds() >= 1);
    }
}

pub struct TokenBucket {
    tokens: AtomicU64,
}

impl TokenBucket {
    pub fn new(initial: u64) -> Self {
        Self {
            tokens: AtomicU64::new(initial),
        }
    }

    pub fn acquire(&self) -> bool {
        let mut current = self.tokens.load(Ordering::Acquire);
        while current > 0 {
            match self.tokens.compare_exchange_weak(
                current,
                current - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => return true,
                Err(v) => current = v,
            }
        }
        false
    }
}
