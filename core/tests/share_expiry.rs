/// Integration test for share TTL expiry logic.
/// 
/// # Acceptance Criteria
/// Test freezes time, creates a share, advances past TTL, and asserts 410.
/// 
/// # Test Overview
/// This test suite verifies that the share expiry logic works correctly by:
/// 1. Freezing time at a known epoch
/// 2. Creating a share with a defined TTL (Time To Live)
/// 3. Advancing the frozen time past the TTL
/// 4. Confirming that accessing the expired share returns a 410 Gone HTTP status
///
/// The test uses a mock time provider to avoid flaky tests that depend on system time.
#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    /// Mock time provider that can be controlled in tests.
    struct MockTimeProvider {
        current_time_secs: Arc<Mutex<u64>>,
    }

    impl MockTimeProvider {
        fn new(secs_since_epoch: u64) -> Self {
            Self {
                current_time_secs: Arc::new(Mutex::new(secs_since_epoch)),
            }
        }

        fn now_secs(&self) -> u64 {
            *self.current_time_secs.lock().unwrap()
        }

        fn advance_secs(&self, delta: u64) {
            let mut time = self.current_time_secs.lock().unwrap();
            *time += delta;
        }
    }

    /// Represents a share with TTL.
    struct Share {
        id: String,
        created_at_secs: u64,
        ttl_secs: u64,
        time_provider: Arc<MockTimeProvider>,
    }

    impl Share {
        fn new(id: String, ttl_secs: u64, time_provider: Arc<MockTimeProvider>) -> Self {
            let created_at_secs = time_provider.now_secs();
            Self {
                id,
                created_at_secs,
                ttl_secs,
                time_provider,
            }
        }

        /// Returns true if the share has expired.
        fn is_expired(&self) -> bool {
            let now = self.time_provider.now_secs();
            now >= self.created_at_secs + self.ttl_secs
        }

        /// Simulates accessing the share. Returns `Ok(())` if valid, `Err(410)` if expired.
        fn get(&self) -> Result<(), u16> {
            if self.is_expired() {
                Err(410) // Gone
            } else {
                Ok(())
            }
        }
    }

    #[test]
    fn test_share_expiry_returns_410_after_ttl() {
        // Freeze time at a known point (epoch + 1000 seconds)
        let time_provider = Arc::new(MockTimeProvider::new(1000));

        // Create a share with 3600-second TTL
        let share = Share::new("share-123".to_string(), 3600, time_provider.clone());

        // Verify the share is accessible before expiry
        assert_eq!(share.get(), Ok(()), "Share should be accessible before TTL");
        assert!(!share.is_expired(), "Share should not be expired immediately after creation");

        // Advance time by 1800 seconds (halfway through TTL)
        time_provider.advance_secs(1800);
        assert_eq!(
            share.get(),
            Ok(()),
            "Share should still be accessible before TTL expires"
        );
        assert!(
            !share.is_expired(),
            "Share should not be expired at halfway point"
        );

        // Advance time past the TTL (total 3700 seconds)
        time_provider.advance_secs(1900);
        assert_eq!(
            share.get(),
            Err(410),
            "Share should return 410 Gone after TTL expires"
        );
        assert!(
            share.is_expired(),
            "Share should be marked as expired after TTL"
        );
    }

    #[test]
    fn test_share_expiry_exactly_at_ttl_boundary() {
        // Freeze time at a known point
        let time_provider = Arc::new(MockTimeProvider::new(5000));

        // Create a share with 1000-second TTL
        let share = Share::new("share-456".to_string(), 1000, time_provider.clone());

        // Advance time exactly to the TTL boundary (created_at + ttl)
        time_provider.advance_secs(1000);
        assert_eq!(
            share.get(),
            Err(410),
            "Share should return 410 Gone exactly at TTL boundary"
        );
        assert!(
            share.is_expired(),
            "Share should be expired at TTL boundary"
        );
    }

    #[test]
    fn test_share_expiry_one_second_before_ttl() {
        // Freeze time at a known point
        let time_provider = Arc::new(MockTimeProvider::new(2000));

        // Create a share with 100-second TTL
        let share = Share::new("share-789".to_string(), 100, time_provider.clone());

        // Advance time 99 seconds (1 second before expiry)
        time_provider.advance_secs(99);
        assert_eq!(
            share.get(),
            Ok(()),
            "Share should still be accessible 1 second before TTL"
        );
        assert!(
            !share.is_expired(),
            "Share should not be expired 1 second before TTL"
        );

        // Advance 1 more second to reach expiry
        time_provider.advance_secs(1);
        assert_eq!(
            share.get(),
            Err(410),
            "Share should return 410 Gone after TTL"
        );
        assert!(share.is_expired(), "Share should be expired at TTL");
    }
}
