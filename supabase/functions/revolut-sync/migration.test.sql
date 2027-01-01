-- Run only against a disposable PostgreSQL database with migration 17 applied.
BEGIN;

DO $test$
DECLARE
    old_id UUID;
    result JSONB;
    tx JSONB := '{
        "id":"sync-test-transfer", "type":"transfer", "state":"completed",
        "completed_at":"2026-01-01T10:00:00Z",
        "legs":[
            {"leg_id":"a", "account_id":"a", "amount":-100, "currency":"EUR", "balance":0},
            {"leg_id":"b", "account_id":"b", "amount":100, "currency":"EUR", "balance":200}
        ]
    }';
    warnings JSONB;
    batch_failed BOOLEAN := false;
    lease_one UUID := gen_random_uuid();
    lease_two UUID := gen_random_uuid();
    lease_three UUID := gen_random_uuid();
BEGIN
    INSERT INTO public.revolut_transactions
        (revolut_transaction_id, revolut_account_id, type, state, amount, currency)
    VALUES ('sync-test-transfer', 'a', 'transfer', 'completed', -100, 'EUR')
    RETURNING id INTO old_id;

    result := public.sync_revolut_transaction(tx);
    IF result->>'status' <> 'synced'
       OR (SELECT count(*) FROM public.revolut_transactions
           WHERE revolut_transaction_id = 'sync-test-transfer') <> 2
       OR NOT EXISTS (SELECT 1 FROM public.revolut_transactions
           WHERE id = old_id AND revolut_leg_id = 'a' AND balance_after = 0) THEN
        RAISE EXCEPTION 'Legacy row or transaction legs were not preserved';
    END IF;

    PERFORM public.sync_revolut_transaction(tx);
    IF (SELECT count(*) FROM public.revolut_transactions
        WHERE revolut_transaction_id = 'sync-test-transfer') <> 2 THEN
        RAISE EXCEPTION 'Synchronization was not idempotent';
    END IF;

    PERFORM public.sync_revolut_transaction(tx #- '{legs,0,balance}');
    IF NOT EXISTS (SELECT 1 FROM public.revolut_transactions
                   WHERE id = old_id AND balance_after = 0) THEN
        RAISE EXCEPTION 'An omitted balance must not erase a known zero balance';
    END IF;

    result := public.sync_revolut_transaction(
        jsonb_set(tx, '{legs,0,amount}', '-101'::jsonb));
    IF result->>'status' <> 'changed' OR NOT EXISTS (
        SELECT 1 FROM public.revolut_transactions WHERE id = old_id AND amount = -100
    ) THEN
        RAISE EXCEPTION 'A changed transaction must not overwrite an existing amount';
    END IF;

    result := public.sync_revolut_transaction(jsonb_set(tx, '{state}', '"reverted"'::jsonb));
    IF result->>'status' <> 'changed' THEN
        RAISE EXCEPTION 'A previously imported reverted transaction must be flagged';
    END IF;

    result := public.sync_revolut_transaction(
        jsonb_set(tx, '{completed_at}', '"2026-01-02T10:00:00Z"'::jsonb));
    IF result->>'status' <> 'changed' THEN
        RAISE EXCEPTION 'A changed completion date must be flagged';
    END IF;

    result := public.sync_revolut_transaction(tx #- '{legs,1}');
    IF result->>'status' <> 'changed'
       OR (SELECT count(*) FROM public.revolut_transactions
           WHERE revolut_transaction_id = 'sync-test-transfer') <> 2 THEN
        RAISE EXCEPTION 'A missing previously imported leg must be flagged and preserved';
    END IF;

    result := public.sync_revolut_transactions(jsonb_build_array(
        tx,
        jsonb_set(jsonb_set(tx, '{id}', '"sync-test-pending"'::jsonb), '{state}', '"pending"'::jsonb),
        jsonb_set(tx, '{state}', '"reverted"'::jsonb)
    ));
    IF result->0->>'status' <> 'synced'
       OR result->1->>'status' <> 'skipped'
       OR result->2->>'status' <> 'changed' THEN
        RAISE EXCEPTION 'Unexpected mixed batch results: %', result;
    END IF;

    BEGIN
        PERFORM public.sync_revolut_transactions(jsonb_build_array(
            jsonb_set(tx, '{id}', '"sync-test-batch"'::jsonb),
            '{"id":"invalid","state":"completed","legs":[]}'::jsonb
        ));
    EXCEPTION WHEN OTHERS THEN
        batch_failed := true;
    END;
    IF NOT batch_failed OR EXISTS (
        SELECT 1 FROM public.revolut_transactions WHERE revolut_transaction_id = 'sync-test-batch'
    ) THEN
        RAISE EXCEPTION 'A failed batch must not leave partial transactions';
    END IF;

    INSERT INTO public.revolut_transactions
        (revolut_transaction_id, revolut_account_id, type, state, amount, currency)
    VALUES ('sync-test-ambiguous', 'a', 'transfer', 'completed', -100, 'EUR');
    result := public.sync_revolut_transaction('{
        "id":"sync-test-ambiguous", "type":"transfer", "state":"completed",
        "completed_at":"2026-01-01T10:00:00Z",
        "legs":[
            {"leg_id":"a", "account_id":"a", "amount":-100, "currency":"EUR"},
            {"leg_id":"b", "account_id":"a", "amount":-100, "currency":"EUR"}
        ]
    }'::jsonb);
    IF result->>'status' <> 'ambiguous'
       OR (SELECT count(*) FROM public.revolut_transactions
           WHERE revolut_transaction_id = 'sync-test-ambiguous') <> 1
       OR NOT EXISTS (SELECT 1 FROM public.revolut_transactions
           WHERE revolut_transaction_id = 'sync-test-ambiguous' AND revolut_leg_id IS NULL) THEN
        RAISE EXCEPTION 'An ambiguous legacy row must remain untouched';
    END IF;

    INSERT INTO public.revolut_accounts (revolut_account_id, name, currency, balance, state)
    VALUES ('a', 'test-a', 'EUR', 0, 'active'),
           ('b', 'test-b', 'EUR', 201, 'active'),
           ('c', 'test-c', 'EUR', 50, 'active'),
           ('d', 'test-d', 'EUR', 10, 'active');
    INSERT INTO public.revolut_transactions
        (revolut_transaction_id, revolut_leg_id, revolut_account_id, type, state,
         amount, currency, completed_at, balance_after)
    VALUES ('sync-test-tie-1', 'a', 'd', 'transfer', 'completed', 5, 'EUR', '2026-01-01T10:00:00Z', 5),
           ('sync-test-tie-2', 'a', 'd', 'transfer', 'completed', 5, 'EUR', '2026-01-01T10:00:00Z', 10);
    warnings := public.revolut_balance_warnings(ARRAY['a', 'b', 'c', 'd']);
    IF jsonb_array_length(warnings) <> 3
       OR NOT EXISTS (SELECT 1 FROM jsonb_array_elements(warnings) AS w
                      WHERE w->>'accountName' = 'test-b' AND w->>'reason' = 'mismatch')
       OR NOT EXISTS (SELECT 1 FROM jsonb_array_elements(warnings) AS w
                      WHERE w->>'accountName' = 'test-c' AND w->>'reason' = 'unavailable')
       OR NOT EXISTS (SELECT 1 FROM jsonb_array_elements(warnings) AS w
                      WHERE w->>'accountName' = 'test-d' AND w->>'reason' = 'ambiguous') THEN
        RAISE EXCEPTION 'Incorrect balance warnings: %', warnings;
    END IF;

    result := public.acquire_revolut_sync(lease_one, '{"cursor":1}'::jsonb);
    IF result <> '{"cursor":1}'::jsonb THEN RAISE EXCEPTION 'Initial cursor missing'; END IF;
    PERFORM public.save_revolut_sync(lease_one, '{"cursor":2}'::jsonb, false, false);
    batch_failed := false;
    BEGIN
        PERFORM public.acquire_revolut_sync(lease_two, '{}'::jsonb);
    EXCEPTION WHEN raise_exception THEN batch_failed := true;
    END;
    IF NOT batch_failed THEN RAISE EXCEPTION 'Concurrent sync lease accepted'; END IF;
    PERFORM public.save_revolut_sync(lease_one, NULL, true, false);
    result := public.acquire_revolut_sync(lease_two, '{}'::jsonb);
    IF result <> '{"cursor":2}'::jsonb THEN RAISE EXCEPTION 'Saved cursor not resumed'; END IF;
    UPDATE public.revolut_sync_progress SET lease_until = clock_timestamp() - interval '1 second';
    result := public.acquire_revolut_sync(lease_three, '{}'::jsonb);
    batch_failed := false;
    BEGIN
        PERFORM public.save_revolut_sync(lease_two, '{}'::jsonb, false, false);
    EXCEPTION WHEN raise_exception THEN batch_failed := true;
    END;
    IF NOT batch_failed THEN RAISE EXCEPTION 'Expired lease accepted'; END IF;
    PERFORM public.save_revolut_sync(lease_three, NULL, false, true);
END
$test$;

ROLLBACK;
