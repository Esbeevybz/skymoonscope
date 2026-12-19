# Price Impact Limit - Comprehensive Test Suite

## Test Organization

Tests are organized into the following categories:

1. **Configuration Tests**: Test getting/setting max price impact limit
2. **Calculation Tests**: Test price impact calculation accuracy
3. **Swap Rejection Tests**: Test that swaps exceeding limit are rejected
4. **Boundary Tests**: Test edge cases and limits
5. **Event Tests**: Test that events are properly emitted
6. **Integration Tests**: Test interaction with other features

## Configuration Tests

### test_get_default_price_impact_limit
- **Purpose**: Verify default price impact limit is 500 bps (5%)
- **Expected**: get_max_price_impact_bps() returns 500
- **Status**: ✓ Implementation verifies

### test_set_price_impact_limit_valid
- **Purpose**: Verify admin can set valid price impact limits
- **Input**: Various valid values (0, 100, 500, 1000, 10000 bps)
- **Expected**: Successfully stores new values
- **Authorization**: Admin required
- **Events**: Emits PriceImpactLimitChangedEvent with old and new values

### test_set_price_impact_limit_invalid
- **Purpose**: Verify invalid values are rejected
- **Input values to reject**:
  - Negative values (-1)
  - Values > 10,000 bps (10001, 100000)
- **Expected**: Returns Error::InvalidFee
- **Authorization**: Admin required

### test_set_price_impact_limit_unauthorized
- **Purpose**: Verify non-admin cannot change limit
- **Input**: Non-admin address attempting to set limit
- **Expected**: Returns Error::Unauthorized
- **Authorization**: Requires auth from non-admin

## Calculation Tests

### test_price_impact_calculation_zero_percent
- **Pool State**: 1000 A, 1000 B (balanced)
- **Swap**: 1 B for X A (very small)
- **Expected Impact**: < 10 bps (< 0.1%)
- **Verification**: Impact calculated correctly as (1 - actual/spot) * 10000

### test_price_impact_calculation_one_percent
- **Pool State**: 1000 A, 1000 B (balanced)
- **Swap**: ~10 B for A (~1% of reserve)
- **Expected Impact**: ~100 bps (≈ 1%)
- **Verification**: Impact matches expected formula

### test_price_impact_calculation_five_percent
- **Pool State**: 1000 A, 1000 B (balanced)
- **Swap**: ~50 B for A (~5% of reserve)
- **Expected Impact**: ~500 bps (≈ 5%)
- **Verification**: Impact matches formula within tolerance

### test_price_impact_calculation_ten_percent
- **Pool State**: 1000 A, 1000 B (balanced)
- **Swap**: ~100 B for A (~10% of reserve)
- **Expected Impact**: ~1050 bps (≈ 10.5% - non-linear due to AMM formula)
- **Verification**: Impact matches formula within tolerance

### test_price_impact_calculation_imbalanced_pool
- **Pool State**: 500 A, 1500 B (3:1 ratio)
- **Swap**: Various amounts
- **Expected**: Impact calculated based on actual reserves, not equal amounts
- **Verification**: Formula accounts for imbalance

### test_price_impact_with_trading_fee
- **Pool State**: 1000 A, 1000 B, fee = 30 bps
- **Swap**: 50 B for A
- **Expected**: Impact includes fee reduction on amount_in
- **Verification**: Price impact calculated on after-fee amount

## Swap Rejection Tests

### test_swap_exact_out_rejected_on_high_impact
- **Setup**: Price impact limit = 500 bps
- **Swap**: swap() function requesting 50% of reserve output
- **Expected Impact**: Would exceed 1000 bps
- **Expected Result**: Error::PriceImpactExceeded
- **Tokens**: Not transferred, pool state unchanged

### test_swap_exact_in_rejected_on_high_impact
- **Setup**: Price impact limit = 500 bps
- **Swap**: swap_exact_in() function with large input
- **Expected Impact**: Would exceed 500 bps
- **Expected Result**: Error::PriceImpactExceeded
- **Tokens**: Not transferred, pool state unchanged

### test_swap_accepted_on_low_impact
- **Setup**: Price impact limit = 500 bps
- **Swap**: 5% input amount
- **Expected Impact**: ~500 bps (at limit)
- **Expected Result**: Swap succeeds
- **Tokens**: Successfully transferred

### test_swap_accepted_on_zero_limit
- **Setup**: Price impact limit = 0 bps (unlimited)
- **Swap**: 50% input amount
- **Expected Impact**: Would normally exceed limit
- **Expected Result**: Swap succeeds (any impact is "within" 0% limit)
- **Note**: 0 bps effectively means unlimited

### test_swap_multiple_rejections
- **Purpose**: Multiple consecutive swaps properly check limit each time
- **Setup**: Pool with 1000 A, 1000 B, limit 500 bps
- **Sequence**:
  1. Swap 10 B for A (impact ~100 bps) - succeeds, updates reserves
  2. Attempt swap 500 B for A (impact would be very high) - rejected
  3. Attempt swap 50 B for A (impact ~500 bps with new reserves) - succeeds

## Boundary Tests

### test_price_impact_limit_zero
- **Setup**: max_price_impact_bps = 0
- **Behavior**: Any swap with > 0 bps impact should be rejected
- **Expected**: Only infinitesimal swaps allowed (effectively pauses swaps)

### test_price_impact_limit_max
- **Setup**: max_price_impact_bps = 10,000 (100%)
- **Behavior**: All swaps allowed regardless of impact
- **Expected**: Even 50% swaps succeed

### test_price_impact_limit_at_boundary
- **Setup**: max_price_impact_bps = 500
- **Test Cases**:
  - Impact = 499 bps → succeeds
  - Impact = 500 bps → succeeds
  - Impact = 501 bps → rejected
- **Verification**: Boundary condition handled correctly

### test_very_small_swap_no_impact
- **Setup**: max_price_impact_bps = 500
- **Swap**: 1 unit into pool with 1,000,000 units
- **Expected Impact**: < 1 bps
- **Expected Result**: Succeeds

### test_very_large_swap_maximum_impact
- **Setup**: max_price_impact_bps = 10000
- **Swap**: 100% of one reserve
- **Expected Impact**: Approaches 100% (by AMM math, never reaches it)
- **Expected Result**: Succeeds (at max limit)

## Event Tests

### test_price_impact_limit_changed_event
- **Purpose**: Verify event is emitted on configuration change
- **Setup**: Admin changes limit from 500 to 1000 bps
- **Event**: PriceImpactLimitChangedEvent
- **Event Fields**:
  - admin: Address of admin making change
  - old_max_price_impact_bps: 500
  - new_max_price_impact_bps: 1000
- **Topics**: ("price_impact_limit_changed",)

### test_no_event_on_same_value
- **Purpose**: Verify event emitted even if setting same value
- **Setup**: Limit = 500, admin calls set_max_price_impact_bps(500)
- **Expected**: Event still emitted (for audit trail)
- **Event Fields**: old=500, new=500

## Integration Tests

### test_price_impact_with_slippage_check
- **Purpose**: Verify price impact check works with slippage protection
- **Setup**: 
  - Price impact limit = 500 bps
  - Slippage limit = min_amount_out
- **Test Scenarios**:
  - Both checks pass → succeeds
  - Price impact fails → rejected (even if slippage passes)
  - Slippage fails → rejected (even if price impact passes)
  - Both fail → rejected with appropriate error

### test_price_impact_with_emergency_pause
- **Purpose**: Verify price impact check works with pause functionality
- **Setup**: SWAP operation paused
- **Swap Attempt**: Any swap with valid price impact
- **Expected**: Rejected due to pause (checked before price impact)
- **Order**: Pause check → Amount validation → Slippage → Price impact

### test_price_impact_persistence
- **Purpose**: Verify price impact limit persists across operations
- **Setup**: Create pool, set limit to 1000 bps
- **Operations**:
  1. Deposit → limit still 1000
  2. Swap (within limit) → limit still 1000
  3. Withdraw → limit still 1000
  4. Verify get_max_price_impact_bps() returns 1000

### test_query_price_impact_bps
- **Purpose**: Verify get_price_impact_bps() returns accurate predictions
- **Setup**: Pool with 1000 A, 1000 B
- **Test**:
  1. Query impact for 10 B in
  2. Perform swap with same amount
  3. Verify queried impact matches actual impact
- **Use Case**: Frontend showing expected impact before execution

## Edge Cases

### test_zero_amount_in
- **Input**: amount_in = 0
- **Expected**: Error::InvalidAmount (before price impact check)

### test_negative_amount
- **Input**: amount_in = -1
- **Expected**: Error::InvalidAmount (before price impact check)

### test_reserve_overflow
- **Setup**: Very large amounts that could overflow
- **Purpose**: Verify price impact calculation handles overflow safely
- **Expected**: Error::InsufficientLiquidity (from calculation error)

### test_very_imbalanced_pool
- **Setup**: 1 A, 1,000,000 B (million to one ratio)
- **Swap**: 1 B for A
- **Expected Impact**: Very high (even small swap has high impact in imbalanced pool)
- **Verification**: Formula correctly captures imbalance

## Gas Efficiency Tests

### test_price_impact_calculation_gas
- **Purpose**: Verify price impact calculation doesn't use excessive gas
- **Operation**: Calculate price impact for typical swap
- **Expected**: Minimal overhead (just arithmetic, no additional storage reads)
- **Comparison**: Should be faster than slippage check (simpler calculation)

## Stress Tests

### test_rapid_configuration_changes
- **Purpose**: Verify limit changes don't interfere with concurrent operations
- **Sequence**:
  1. Admin A sets limit to 100 bps
  2. User attempts swap that would fail at 100 bps
  3. Admin B sets limit to 1000 bps
  4. Same user retries swap - should now succeed
- **Expected**: Each operation uses current limit

### test_many_swaps_with_limit
- **Purpose**: Verify limit stays enforced across many operations
- **Setup**: 100 consecutive swaps with varying sizes
- **Expected**: 
  - Small swaps (< limit) all succeed
  - Large swaps (> limit) all rejected with PriceImpactExceeded
  - Pool state remains consistent

### test_extreme_pool_imbalance
- **Setup**: Gradually swap one reserve to 99%, other to 1%
- **Purpose**: Verify price impact limit prevents extreme imbalances
- **Expected**: 
  - After ~90% swap, further large swaps rejected
  - Pool becomes stable at high imbalance
  - Price impact for small swaps in imbalanced pool is high

## Documentation/Reference Tests

### test_default_max_price_impact_matches_spec
- **Spec Requirement**: Default is 500 bps (5%)
- **Verification**: DEFAULT_MAX_PRICE_IMPACT_BPS constant = 500
- **Pool init**: Initializes with 500 bps

### test_max_limit_matches_spec
- **Spec Requirement**: Maximum configurable limit is 10,000 bps (100%)
- **Verification**: MAX_PRICE_IMPACT_BPS_LIMIT constant = 10_000

### test_price_impact_formula_matches_spec
- **Formula**: (1 - actual_price / spot_price) * 10_000
- **Verification**: calculate_price_impact_bps() implements this correctly

## Test Execution

### Running All Tests
```bash
cd contracts/liquidity_pool
cargo test price_impact
```

### Running Specific Test Category
```bash
# Configuration tests
cargo test test_set_price_impact_limit

# Calculation tests
cargo test test_price_impact_calculation

# Swap rejection tests  
cargo test test_swap.*rejected

# Event tests
cargo test test_.*event
```

### Test Coverage Target
- **Statement Coverage**: 100% of price impact code
- **Branch Coverage**: 100% of error conditions
- **Integration Coverage**: All interactions with other features

## Known Limitations

1. **Precision**: Price impact calculation uses i128 integer arithmetic, potential rounding effects for very small amounts
2. **Oracle**: Does not account for oracle price (uses only pool reserves)
3. **Composability**: Each swap is checked independently; no cross-swap price impact aggregation
4. **Time**: No time-weighted average price (TWAP) support

## Future Test Additions

1. Integration with dynamic fee oracle
2. Multi-hop swap price impact aggregation
3. Time-weighted impact averages
4. Impact-based fee adjustments (graduated fees)
5. Circuit breaker triggers on sustained high impact
