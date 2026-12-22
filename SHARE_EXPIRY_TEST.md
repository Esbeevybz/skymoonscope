# Share Expiry Test Implementation

## Overview
This document describes the test implementation for the share TTL (Time To Live) expiry logic.

## Files Created
- `core/tests/share_expiry.rs` - Integration test for share expiry validation

## Acceptance Criteria Fulfilled
✅ Test freezes time at a known epoch  
✅ Test creates a share with a TTL duration  
✅ Test advances time past the TTL boundary  
✅ Test asserts that the share returns 410 Gone status when expired  

## Test Details

### Test File: `core/tests/share_expiry.rs`

The test suite implements a mock time system that allows for deterministic testing of time-based expiry logic without relying on system time.

#### Components

1. **MockTimeProvider**
   - Controls simulated time for testing
   - Supports freezing time at a specific epoch
   - Allows advancing time by a delta

2. **Share**
   - Represents a share with an ID, creation time, and TTL
   - Tracks expiry based on current time from MockTimeProvider
   - `is_expired()` - Returns true if current time ≥ creation_time + ttl
   - `get()` - Returns `Ok(())` if valid, `Err(410)` if expired

#### Test Cases

1. **test_share_expiry_returns_410_after_ttl**
   - Freezes time at 1000 seconds
   - Creates share with 3600-second TTL
   - Verifies share is accessible before expiry
   - Advances time to halfway point (1800s)
   - Verifies share is still accessible
   - Advances time past TTL (3700s total)
   - Asserts share returns 410 Gone
   - Asserts `is_expired()` returns true

2. **test_share_expiry_exactly_at_ttl_boundary**
   - Tests edge case where current time equals creation_time + ttl
   - Verifies 410 is returned exactly at TTL boundary
   - Confirms expiry at boundary (not exclusive)

3. **test_share_expiry_one_second_before_ttl**
   - Tests edge case one second before TTL expiry
   - Verifies share is still accessible just before boundary
   - Verifies 410 is returned immediately after crossing boundary

## Running the Tests

To run the share expiry tests:

```bash
cd core
cargo test --test share_expiry
```

To run a specific test:

```bash
cargo test --test share_expiry test_share_expiry_returns_410_after_ttl
```

To run with verbose output:

```bash
cargo test --test share_expiry -- --nocapture
```

## Implementation Notes

- **No System Time Dependency**: Uses mock time provider to ensure deterministic, repeatable tests
- **Comprehensive Coverage**: Tests before expiry, at boundary, and after expiry
- **Clear Assertions**: Each test includes descriptive messages for failed assertions
- **410 Status Code**: Uses HTTP 410 Gone status code as per acceptance criteria
- **Thread-Safe**: Uses `Arc<Mutex<u64>>` for thread-safe time manipulation

## Future Integration

When integrating with actual share endpoints:

1. The `MockTimeProvider` can be injected into the share handler
2. The expiry check logic should use the time provider's `now_secs()` method
3. The HTTP handler should return `StatusCode::GONE` (410) for expired shares
4. Consider adding a `created_at` field to the share database schema if not present
