BEGIN;
INSERT INTO public.revolut_accounts (revolut_account_id, name, currency, balance, state)
VALUES ('empty-zero-test', 'empty-zero-test', 'GBP', 0, 'active'),
       ('null-balance-test', 'null-balance-test', 'GBP', NULL, 'active'),
       ('empty-nonzero-test', 'empty-nonzero-test', 'GBP', 5, 'active'),
       ('missing-balance-test', 'missing-balance-test', 'GBP', 0, 'active'),
       ('mismatch-test', 'mismatch-test', 'GBP', 0, 'active');
INSERT INTO public.revolut_transactions
    (revolut_transaction_id, revolut_leg_id, revolut_account_id, type, state,
     amount, currency, completed_at, balance_after)
VALUES ('missing-balance-test', 'leg', 'missing-balance-test', 'transfer', 'completed',
        1, 'GBP', '2026-01-01T10:00:00Z', NULL),
       ('mismatch-test', 'leg', 'mismatch-test', 'transfer', 'completed',
        1, 'GBP', '2026-01-01T10:00:00Z', 1);
DO $test$
DECLARE
    warnings JSONB := public.revolut_balance_warnings(
        ARRAY['empty-zero-test', 'null-balance-test', 'empty-nonzero-test', 'missing-balance-test', 'mismatch-test']);
BEGIN
    IF jsonb_array_length(warnings) <> 4
       OR EXISTS (SELECT 1 FROM jsonb_array_elements(warnings) AS w WHERE w->>'accountName' = 'empty-zero-test')
       OR NOT EXISTS (SELECT 1 FROM jsonb_array_elements(warnings) AS w WHERE w->>'accountName' = 'null-balance-test' AND w->>'reason' = 'unavailable')
       OR NOT EXISTS (SELECT 1 FROM jsonb_array_elements(warnings) AS w WHERE w->>'accountName' = 'empty-nonzero-test' AND w->>'reason' = 'unavailable')
       OR NOT EXISTS (SELECT 1 FROM jsonb_array_elements(warnings) AS w WHERE w->>'accountName' = 'missing-balance-test' AND w->>'reason' = 'unavailable')
       OR NOT EXISTS (SELECT 1 FROM jsonb_array_elements(warnings) AS w WHERE w->>'accountName' = 'mismatch-test' AND w->>'reason' = 'mismatch') THEN
        RAISE EXCEPTION 'Incorrect balance warnings: %', warnings;
    END IF;
END
$test$;
ROLLBACK;
