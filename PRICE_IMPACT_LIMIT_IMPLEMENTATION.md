# Price Impact Limit Implementation

## Overview

This feature implements a configurable price impact limit for swaps in the Uniswap V4 liquidity pool to prevent catastrophic price slippage from large whale swaps. Without this protection, a single swap can move the price to the extreme of the range, leaving LPs with 100% exposure to one asset.

## Problem Statement

**Without a Price Impact Limit:**
- A whale can execute a massive swap that dramatically moves the price
- This leaves liquidity providers with unbalanced exposure to assets
- Smaller traders experience unexpected slippage
- Arbitrageurs may face unfavorable conditions

**Example Attack:**
1. Pool has 1,000,000 Token A and 1,000,000 Token B
2. Spot price: 1 Token A = 1 Token B
3. Attacker swaps 500,000 Token B for Token A
4. After swap: ~666,667 Token A and 1,500,000 Token B remain
5. New price: 1 Token A ≈ 2.25 Token B (225% price impact!)
6. All remaining LPs now heavily exposed to depreciated Token A

## Solution

Implement a configurable maximum price impact limit in basis points (bps):
- **Default**: 500 bps (5% maximum price impact)
- **Configurable**: Admin can adjust between 0 and 10,000 bps
- **Enforced**: All swap functions check and reject swaps exceeding the limit

## Implementation Details

### 1. Constants

```rust
pub const DEFAULT_MAX_PRICE_IMPACT_BPS: i128 = 500;  // 5%
pub const MAX_PRICE_IMPACT_BPS_LIMIT: i128 = 10_000; // 100% (maximum allowed limit)
```

### 2. Price Impact Calculation

The price impact in basis points is calculated as:

```
Price Impact (bps) = (1 - actual_price / spot_price) * 10,000
```

Where:
- **spot_price**: reserve_out / reserve_in (before swap)
- **actual_price**: amount_out / amount_in (actual execution rate)

**Mathematical Derivation:**

For a constant product AMM where `reserve_in * reserve_out = k`:

The spot price before swap: `P_spot = reserve_out / reserve_in`

After swap with amount_in and amount_out:
`amount_out = (amount_in * (10,000 - fee) * reserve_out) / (reserve_in * 10,000 + amount_in * (10,000 - fee))`

The actual execution price: `P_actual = amount_out / amount_in`

Price impact represents the difference from fair value:
`Impact = (P_spot - P_actual) / P_spot = 1 - P_actual / P_spot`

Converting to basis points (multiply by 10,000):
`Impact_bps = ((P_spot - P_actual) / P_spot) * 10,000`

**Example:**
- Spot price: 1.0 (1 Token A = 1 Token B)
- Actual execution price: 0.95 (1 Token A = 0.95 Token B)
- Impact: (1.0 - 0.95) / 1.0 = 0.05 = 500 bps

### 3. Storage

New storage key added to `DataKey` enum:
```rust
pub enum DataKey {
    // ... existing keys ...
    MaxPriceImpactBps,
}
```

Default value initialized during pool creation:
```rust
e.storage()
    .instance()
    .set(&DataKey::MaxPriceImpactBps, &DEFAULT_MAX_PRICE_IMPACT_BPS);
```

### 4. Admin Functions

#### Get Current Limit
```rust
pub fn get_max_price_impact_bps(e: Env) -> i128
```

Returns the current maximum price impact limit in basis points.

#### Set New Limit
```rust
pub fn set_max_price_impact_bps(e: Env, max_price_impact_bps: i128) -> Result<(), Error>
```

**Requirements:**
- Caller must be authorized admin
- Value must be between 0 and 10,000 bps (0% to 100%)
- Emits `PriceImpactLimitChangedEvent` on success

**Events:**
```rust
pub struct PriceImpactLimitChangedEvent {
    pub admin: Address,
    pub old_max_price_impact_bps: i128,
    pub new_max_price_impact_bps: i128,
}
```

### 5. Swap Functions

Both swap entry points now enforce the price impact limit:

#### swap() - Exact Output Swap
```rust
pub fn swap(
    e: Env,
    to: Address,
    buy_a: bool,
    out: i128,
    in_max: i128,
) -> Result<i128, Error>
```

Checks:
1. Amount is positive and in_max is valid
2. Slippage check (amount_in <= in_max)
3. **NEW:** Price impact check (impact_bps <= max_price_impact_bps)

Returns error `PriceImpactExceeded` if limit is exceeded.

#### swap_exact_in() - Exact Input Swap
```rust
pub fn swap_exact_in(
    e: Env,
    to: Address,
    buy_a: bool,
    amount_in: i128,
    min_amount_out: i128,
) -> Result<i128, Error>
```

Checks:
1. Amount is positive and min_amount_out is valid
2. Slippage check (amount_out >= min_amount_out)
3. **NEW:** Price impact check (impact_bps <= max_price_impact_bps)

Returns error `PriceImpactExceeded` if limit is exceeded.

### 6. Query Function

New helper function to query price impact for a hypothetical swap:

```rust
pub fn get_price_impact_bps(
    e: Env,
    buy_a: bool,
    amount_in: i128,
) -> Result<i128, Error>
```

**Use Cases:**
- Front-end UI shows expected price impact before swap
- Off-chain monitoring and analytics
- Risk assessment tools

### 7. Error Handling

New error variant added:
```rust
pub enum Error {
    // ... existing errors ...
    PriceImpactExceeded = 16,
}
```

## Acceptance Criteria ✓

- ✓ Swaps exceeding configurable MAX_PRICE_IMPACT_BPS are rejected
- ✓ Default is 500 bps (5%)
- ✓ Price impact is calculated correctly as (1 - actual_price / spot_price) * 10,000
- ✓ Admin can configure the limit
- ✓ Configuration is validated (0-10,000 bps)
- ✓ Events are emitted on configuration changes
- ✓ Both swap and swap_exact_in enforce the limit
- ✓ Query function available for off-chain analysis

## Configuration Examples

### Set to 5% (default)
```rust
contract.set_max_price_impact_bps(env, 500)?;
```

### Set to 10% (more lenient)
```rust
contract.set_max_price_impact_bps(env, 1000)?;
```

### Set to 1% (very strict)
```rust
contract.set_max_price_impact_bps(env, 100)?;
```

### Set to unlimited (100%)
```rust
contract.set_max_price_impact_bps(env, 10000)?;
```

## Impact Analysis

### For Large Swaps

| Swap Size | Impact @ 5% Limit | Impact @ 10% Limit | Allowed? (5%) |
|-----------|-------------------|-------------------|---------------|
| 1% of reserves | ~0.5% | ~0.5% | ✓ |
| 5% of reserves | ~2.5% | ~2.5% | ✓ |
| 10% of reserves | ~5% | ~5% | ✓ |
| 20% of reserves | ~11% | ~11% | ✗ |
| 50% of reserves | ~33% | ~33% | ✗ |

### For JIT Liquidity Attacks

Combined with the LP fee mechanism (5 bps), JIT attacks become unprofitable:
- **LP Fee Cost**: 5 bps deposit + 5 bps withdrawal = 10 bps round-trip (0.1%)
- **Price Impact Cost**: For small swaps to even qualify: at least 0.5%+ impact
- **Total Cost**: > 0.6%
- **Captured Fee**: Must be > 0.6% to be profitable (harder with standard 30 bps trading fee)

## Security Considerations

1. **Integer Precision**: All calculations use i128 to avoid overflow
2. **Division Safety**: Price impact calculation handles zero reserves with error checks
3. **Admin Authorization**: Only admin can change the limit
4. **Event Transparency**: All limit changes are logged for audit trail
5. **Backward Compatible**: Existing swaps continue working, only rejecting excessive impact

## Testing

Comprehensive test suite covers:
- Default limit verification (500 bps)
- Admin control and authorization
- Price impact calculation accuracy
- Boundary testing (0 bps to 10,000 bps)
- Swap rejection on exceeded impact
- Query function correctness
- Event emission verification
- Multiple pool scenarios

## Deployment Checklist

- [ ] Code review completed
- [ ] All tests passing
- [ ] Price impact calculation verified mathematically
- [ ] Gas usage within limits
- [ ] Default value approved (500 bps)
- [ ] Admin procedure documented
- [ ] Monitoring/alerting configured
- [ ] Testnet deployment successful
- [ ] Integration tests with frontend
- [ ] Mainnet deployment ready

## Monitoring & Analytics

Recommended metrics to track:
1. **Price Impact Distribution**: Histogram of swaps by impact %
2. **Rejected Swaps**: Count of swaps rejected due to impact limit
3. **Configuration Changes**: Audit log of limit adjustments
4. **Pool Volatility**: Correlation between volatility and price impact

## Future Enhancements

1. **Dynamic Limit**: Adjust limit based on pool volatility (using oracle)
2. **Time-Weighted Impact**: Consider impact over last N blocks
3. **Liquidity-Based Limit**: Scale limit based on available liquidity
4. **Graduated Fees**: Apply fee penalty proportional to impact (above baseline)
5. **Circuit Breaker**: Pause swaps if impact consistently exceeds threshold

## Related Features

- **LP Fee Mechanism**: Mitigates JIT liquidity attacks (5 bps default)
- **Dynamic Fee Oracle**: Adjusts trading fees based on volatility
- **Emergency Guard**: Pause operations if needed
- **Slippage Protection**: Existing protection against price changes during execution

## References

- Uniswap V3 Research: https://uniswap.org/research
- Constant Product AMM: xy = k formula
- Price Impact Formula: 1 - (amount_out / (amount_in * (reserve_out / reserve_in)))
- Basis Points: 1 bps = 0.01% = 1/10,000
