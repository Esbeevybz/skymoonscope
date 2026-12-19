-- Migration 006: Covering indexes for the fee analytics join pattern
--
-- The fee analytics dashboard query joins fee_records, market_conditions and
-- fee_history on ledger_sequence / contract_id and filters/selects fee amount,
-- timestamp and market fee metrics. Without covering indexes these joins fall
-- back to full table scans + temp B-trees, pushing P95 above 2s at 1M rows.
--
-- All statements are idempotent (IF NOT EXISTS) so the migration can be
-- re-run safely.

-- fee_records: join on ledger_sequence, filter by contract_id, select fee
-- amount and timestamp. Covering index lets SQLite satisfy the join and the
-- projected columns from the index alone (index-only scan).
CREATE INDEX IF NOT EXISTS idx_fee_records_contract_ledger_covering
    ON fee_records (contract_id, ledger_sequence)
    INCLUDE (fee_amount, timestamp);

-- fee_records: ledger-only access path for analytics queries that aggregate
-- across all contracts for a ledger range.
CREATE INDEX IF NOT EXISTS idx_fee_records_ledger_covering
    ON fee_records (ledger_sequence)
    INCLUDE (contract_id, fee_amount, timestamp);

-- market_conditions: joined on ledger_sequence, selects fee/base fee metrics
-- and timestamp.
CREATE INDEX IF NOT EXISTS idx_market_conditions_ledger_covering
    ON market_conditions (ledger_sequence)
    INCLUDE (base_fee, fee_multiplier, timestamp);

-- fee_history: joined on contract_id + ledger_sequence, selects historical
-- fee values and timestamp.
CREATE INDEX IF NOT EXISTS idx_fee_history_contract_ledger_covering
    ON fee_history (contract_id, ledger_sequence)
    INCLUDE (fee_amount, timestamp);

-- fee_history: ledger-only access path for cross-contract range scans.
CREATE INDEX IF NOT EXISTS idx_fee_history_ledger_covering
    ON fee_history (ledger_sequence)
    INCLUDE (contract_id, fee_amount, timestamp);

-- Verification (run manually against a 1M-row dataset):
--   EXPLAIN QUERY PLAN
--   SELECT fr.contract_id, fr.ledger_sequence, fr.fee_amount, fr.timestamp,
--          mc.base_fee, mc.fee_multiplier, fh.fee_amount AS hist_fee
--   FROM fee_records fr
--   JOIN market_conditions mc ON mc.ledger_sequence = fr.ledger_sequence
--   JOIN fee_history fh
--     ON fh.contract_id = fr.contract_id
--    AND fh.ledger_sequence = fr.ledger_sequence
--   WHERE fr.contract_id = ? AND fr.ledger_sequence BETWEEN ? AND ?;
--
-- Expected plan: SEARCH fr USING COVERING INDEX
--   idx_fee_records_contract_ledger_covering, and SEARCH ... USING COVERING
--   INDEX for mc and fh (no SCAN / USE TEMP B-TREE FOR ORDER BY).
-- Target: P95 < 100 ms on 1M rows.