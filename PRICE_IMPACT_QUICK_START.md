# Price Impact Limit - Quick Start Guide

## What Is It?

A configurable limit on how much a swap can move the price (measured in basis points). Prevents whale swaps from causing extreme price slippage.

## Default Behavior

- **Default Limit**: 500 bps (5%)
- **Min Limit**: 0 bps (effectively unlimited)
- **Max Limit**: 10,000 bps (100%)

## Common Operations

### Check Current Limit
```rust
let current_limit = contract.get_max_price_impact_bps(env);
// Returns 500 (default) or current admin setting
```

### Change Limit (Admin Only)
```rust
contract.set_max_price_impact_bps(env, 1000)?;
// Admin must call this to change from 500 to 1000 bps (10%)
```

### Preview Impact Before Swap
```rust
let impact_bps = contract.get_price_impact_bps(env, true, 100)?;
// Returns expected price impact in basis points (0-10000)
// Can be used in UI to warn users
```

### Execute Swap (Impact Checked Automatically)
```rust
// swap_exact_in already checks price impact
let amount_out = contract.swap_exact_in(
    env,
    user_address,
    true,   // buy_a (token direction)
    100,    // amount_in
    90,     // min_amount_out (slippage protection)
)?;
// Returns error if price impact exceeds limit
```

## Common Scenarios

### Scenario 1: User Wants to Know Impact
```
1. Frontend calls get_price_impact_bps(env, buy_a, amount)
2. Gets 450 bps (4.5%)
3. Shows "Impact: 4.5%" to user
4. User clicks swap
5. Contract checks impact again during execution
6. Swap succeeds because 450 < 500 bps limit
```

### Scenario 2: Admin Wants Stricter Limit
```
1. Admin calls set_max_price_impact_bps(env, 100) // 1%
2. User attempts large swap (would have 5% impact)
3. Contract rejects swap with PriceImpactExceeded error
4. User gets message "Price impact too high, try smaller amount"
5. Admin can later call set_max_price_impact_bps(env, 1000) // back to 10%
```

### Scenario 3: Monitoring Price Impact
```
1. App tracks all rejected swaps due to PriceImpactExceeded
2. If many rejections → pool becoming imbalanced
3. Admin can:
   - Increase limit if intended
   - Or rebalance pool via other mechanisms
```

## Price Impact Formula

```
Impact (bps) = (1 - actual_price / spot_price) * 10,000
```

**In Plain English:**
- Compare what user actually gets vs fair market price
- Express as percentage
- 500 bps = 5% difference

**Example:**
- Fair price: 1 Token A = 1 Token B
- Actual price after swap: 1 Token A = 0.95 Token B
- Impact: (1 - 0.95/1) * 10,000 = 500 bps (5%)

## Error Handling

### When Swap Is Rejected
```rust
let result = contract.swap_exact_in(env, user, true, amount, min_out);

match result {
    Ok(amount_out) => {
        // Swap succeeded
    }
    Err(Error::PriceImpactExceeded) => {
        // Impact too high - suggest:
        // 1. Reduce swap amount
        // 2. Split into multiple smaller swaps
        // 3. Increase slippage tolerance
    }
    Err(Error::SlippageExceeded) => {
        // Different error - price moved too much
    }
    Err(e) => {
        // Other error
    }
}
```

## Common Questions

### Q: What if I want unlimited swaps?
**A**: Set limit to 10,000 bps (100%)
```rust
contract.set_max_price_impact_bps(env, 10_000)?;
```

### Q: What if I want to prevent large swaps?
**A**: Set limit to 100 bps (1%)
```rust
contract.set_max_price_impact_bps(env, 100)?;
```

### Q: Who can change the limit?
**A**: Only the admin can call `set_max_price_impact_bps()`

### Q: Does this prevent MEV attacks?
**A**: It limits price slippage, which is one component of MEV. Combined with LP fees, it makes MEV extraction harder.

### Q: How is this different from slippage?
**A**: 
- **Slippage**: User controls min_amount_out before swap (how much they're willing to lose)
- **Price Impact**: Protocol prevents swaps that would move price too much (protects LPs)

Both protect the user, but different ways.

### Q: Can I use 0 bps limit?
**A**: Yes, but effectively pauses all swaps since any swap has some impact.

## Configuration Best Practices

| Use Case | Recommended Limit | Reason |
|----------|-------------------|--------|
| Retail pool (small cap) | 100-250 bps (1-2.5%) | Tight limit protects LPs |
| Standard pool | 500 bps (5%) | DEFAULT - good balance |
| Large pool (major pair) | 1000+ bps (10%+) | More liquidity, can tolerate more |
| Development/testing | 10,000 bps (100%) | Unlimited for testing |

## Monitoring

### Recommended Alerts

**Alert 1: Many swaps rejected**
```
If PriceImpactExceeded errors > 50 per day
→ Pool might be imbalanced
→ Consider rebalancing
```

**Alert 2: Limit changes**
```
Whenever admin calls set_max_price_impact_bps()
→ Log who changed it, old value, new value
→ For audit trail
```

**Alert 3: High impact swaps**
```
If impact approaching limit on successful swaps
→ Pool getting imbalanced
→ Monitor volatility
```

## Examples in Code

### Frontend Check Impact
```javascript
// Before showing swap UI
const impact = await contract.get_price_impact_bps(env, buy_a, amount);
if (impact > 500) {
    showWarning(`High impact: ${impact/100}%`);
}
```

### Admin Configuration Script
```rust
// Set to conservative 1%
set_max_price_impact_bps(env, 100)?;

// Later, relax to 5% after LP feedback
set_max_price_impact_bps(env, 500)?;

// Get current setting
let limit = get_max_price_impact_bps(env);
```

### Swap with Impact Check
```rust
// User attempts 50 B → A swap
let impact = contract.get_price_impact_bps(env, true, 50)?;

if impact > 500 {
    // User: "Impact 7%, want to continue?" → Yes
    // Try swap anyway (might still work, depends on exact reserves)
}

let out = contract.swap_exact_in(env, user, true, 50, min_out)?;
```

## Troubleshooting

### "PriceImpactExceeded"
1. Check current limit: `get_max_price_impact_bps(env)`
2. Check swap impact: `get_price_impact_bps(env, buy_a, amount)`
3. If impact > limit:
   - Reduce swap amount
   - Or ask admin to increase limit

### "Impact seems wrong"
1. Verify formula: `(1 - actual/spot) * 10000`
2. Check pool reserves: `get_reserves(env)`
3. Calculate manually:
   - Spot price = reserve_b / reserve_a
   - Actual price = amount_out / amount_in
   - Impact = (spot - actual) / spot * 10000

### "Can't change limit"
1. Verify you're admin: `get_admin(env)`
2. Verify auth passed: `address.require_auth()`
3. Verify value in range: 0 to 10,000 bps

## Deployment Steps

1. **Deploy** contract with default 500 bps limit
2. **Test** with various swap sizes
3. **Monitor** impact of real trades
4. **Adjust** limit based on pool characteristics
5. **Document** final setting for team

## See Also

- **Full Implementation**: PRICE_IMPACT_LIMIT_IMPLEMENTATION.md
- **Test Suite**: PRICE_IMPACT_TESTS.md
- **Summary**: PRICE_IMPACT_FEATURE_SUMMARY.md
