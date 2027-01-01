-- Keep the existing row IDs so references to the old import remain valid.
DO $migration$
BEGIN
    IF to_regclass('public.revolut_transactions') IS NULL THEN
        RETURN;
    END IF;

    ALTER TABLE public.revolut_transactions ADD COLUMN revolut_leg_id TEXT;
    ALTER TABLE public.revolut_transactions
        DROP CONSTRAINT IF EXISTS revolut_transactions_revolut_transaction_id_key;
    CREATE UNIQUE INDEX revolut_transactions_leg_key
        ON public.revolut_transactions (revolut_transaction_id, revolut_leg_id);
    CREATE UNIQUE INDEX revolut_transactions_unidentified_leg_key
        ON public.revolut_transactions (revolut_transaction_id)
        WHERE revolut_leg_id IS NULL;
    CREATE TABLE public.revolut_sync_progress (
        id BOOLEAN PRIMARY KEY DEFAULT true CHECK (id),
        state JSONB NOT NULL,
        lease_token UUID,
        lease_until TIMESTAMPTZ
    );
    ALTER TABLE public.revolut_sync_progress ENABLE ROW LEVEL SECURITY;
    REVOKE ALL ON public.revolut_sync_progress FROM PUBLIC;
END
$migration$;

CREATE OR REPLACE FUNCTION public.acquire_revolut_sync(p_token UUID, p_initial JSONB)
RETURNS JSONB LANGUAGE plpgsql SET search_path = pg_catalog, public AS $function$
DECLARE current_state JSONB;
BEGIN
    INSERT INTO public.revolut_sync_progress (id, state) VALUES (true, p_initial)
    ON CONFLICT (id) DO NOTHING;
    UPDATE public.revolut_sync_progress
    SET lease_token = p_token, lease_until = clock_timestamp() + INTERVAL '2 minutes'
    WHERE id AND (lease_token IS NULL OR lease_until < clock_timestamp())
    RETURNING state INTO current_state;
    IF NOT FOUND THEN RAISE EXCEPTION 'Revolut synchronization is already running'; END IF;
    RETURN current_state;
END
$function$;

CREATE OR REPLACE FUNCTION public.save_revolut_sync(p_token UUID, p_state JSONB, p_release BOOLEAN, p_complete BOOLEAN)
RETURNS VOID LANGUAGE plpgsql SET search_path = pg_catalog, public AS $function$
BEGIN
    IF p_complete THEN
        DELETE FROM public.revolut_sync_progress WHERE id AND lease_token = p_token AND lease_until > clock_timestamp();
    ELSE
        UPDATE public.revolut_sync_progress
        SET state = COALESCE(p_state, state),
            lease_token = CASE WHEN p_release THEN NULL ELSE p_token END,
            lease_until = CASE WHEN p_release THEN NULL ELSE clock_timestamp() + INTERVAL '2 minutes' END
        WHERE id AND lease_token = p_token AND lease_until > clock_timestamp();
    END IF;
    IF NOT FOUND THEN RAISE EXCEPTION 'Revolut synchronization lease expired'; END IF;
END
$function$;

-- One transaction is imported atomically. An old row is adopted only when
-- exactly one returned leg matches its account, amount and currency.
CREATE OR REPLACE FUNCTION public.sync_revolut_transaction(p_transaction JSONB)
RETURNS JSONB
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $function$
DECLARE
    transaction_id TEXT := p_transaction->>'id';
    legacy RECORD;
    match_count INTEGER;
    match_leg_id TEXT;
    leg JSONB;
BEGIN
    IF transaction_id IS NULL OR transaction_id = '' OR p_transaction->>'state' IS NULL THEN
        RAISE EXCEPTION 'Invalid Revolut transaction';
    END IF;

    PERFORM pg_advisory_xact_lock(hashtextextended(transaction_id, 0));
    IF p_transaction->>'state' <> 'completed' THEN
        IF EXISTS (SELECT 1 FROM public.revolut_transactions
                   WHERE revolut_transaction_id = transaction_id) THEN
            RETURN jsonb_build_object('status', 'changed', 'transactionId', transaction_id);
        END IF;
        RETURN jsonb_build_object('status', 'skipped');
    END IF;

    IF p_transaction->>'completed_at' IS NULL
       OR jsonb_typeof(p_transaction->'legs') IS DISTINCT FROM 'array'
       OR jsonb_array_length(p_transaction->'legs') = 0 THEN
        RAISE EXCEPTION 'Invalid completed Revolut transaction';
    END IF;

    IF EXISTS (
        SELECT 1 FROM jsonb_array_elements(p_transaction->'legs') AS x(item)
        WHERE NULLIF(item->>'leg_id', '') IS NULL
           OR NULLIF(item->>'account_id', '') IS NULL
           OR NULLIF(item->>'currency', '') IS NULL
           OR item->>'amount' IS NULL
    ) OR EXISTS (
        SELECT 1 FROM jsonb_array_elements(p_transaction->'legs') AS x(item)
        GROUP BY item->>'leg_id' HAVING count(*) > 1
    ) THEN
        RAISE EXCEPTION 'Invalid or duplicate Revolut transaction leg';
    END IF;

    SELECT id, revolut_account_id, currency, amount, completed_at INTO legacy
    FROM public.revolut_transactions
    WHERE revolut_transaction_id = transaction_id AND revolut_leg_id IS NULL
    FOR UPDATE;

    IF FOUND THEN
        IF legacy.completed_at IS NOT NULL
           AND legacy.completed_at IS DISTINCT FROM (p_transaction->>'completed_at')::timestamptz THEN
            RETURN jsonb_build_object('status', 'changed', 'transactionId', transaction_id);
        END IF;
        SELECT count(*), min(item->>'leg_id') INTO match_count, match_leg_id
        FROM jsonb_array_elements(p_transaction->'legs') AS x(item)
        WHERE item->>'account_id' = legacy.revolut_account_id
          AND item->>'currency' = legacy.currency
          AND (item->>'amount')::numeric = legacy.amount;
        IF match_count <> 1 OR EXISTS (
            SELECT 1 FROM public.revolut_transactions
            WHERE revolut_transaction_id = transaction_id AND revolut_leg_id = match_leg_id
        ) THEN
            RETURN jsonb_build_object('status', 'ambiguous', 'transactionId', transaction_id);
        END IF;
    END IF;

    IF EXISTS (
        SELECT 1 FROM public.revolut_transactions t
        WHERE t.revolut_transaction_id = transaction_id
          AND t.revolut_leg_id IS NOT NULL
          AND NOT EXISTS (
              SELECT 1 FROM jsonb_array_elements(p_transaction->'legs') AS x(item)
              WHERE item->>'leg_id' = t.revolut_leg_id
          )
    ) OR EXISTS (
        SELECT 1
        FROM public.revolut_transactions t
        JOIN jsonb_array_elements(p_transaction->'legs') AS x(item)
          ON t.revolut_leg_id = item->>'leg_id'
        WHERE t.revolut_transaction_id = transaction_id
          AND (t.revolut_account_id IS DISTINCT FROM item->>'account_id'
            OR t.currency IS DISTINCT FROM item->>'currency'
            OR t.amount IS DISTINCT FROM (item->>'amount')::numeric
            OR (t.completed_at IS NOT NULL
                AND t.completed_at IS DISTINCT FROM (p_transaction->>'completed_at')::timestamptz))
    ) THEN
        RETURN jsonb_build_object('status', 'changed', 'transactionId', transaction_id);
    END IF;

    IF match_leg_id IS NOT NULL THEN
        UPDATE public.revolut_transactions SET revolut_leg_id = match_leg_id WHERE id = legacy.id;
    END IF;

    FOR leg IN SELECT value FROM jsonb_array_elements(p_transaction->'legs')
    LOOP
        INSERT INTO public.revolut_transactions (
            revolut_transaction_id, revolut_leg_id, revolut_account_id,
            type, state, currency, amount, description, merchant_name,
            merchant_category, completed_at, balance_after
        ) VALUES (
            transaction_id, leg->>'leg_id', leg->>'account_id',
            p_transaction->>'type', p_transaction->>'state', leg->>'currency',
            (leg->>'amount')::numeric, COALESCE(leg->>'description', p_transaction->>'reference'),
            COALESCE(p_transaction->'merchant'->>'name', leg->'merchant'->>'name'),
            COALESCE(p_transaction->'merchant'->>'category_code', leg->'merchant'->>'category'),
            (p_transaction->>'completed_at')::timestamptz,
            (leg->>'balance')::numeric
        )
        ON CONFLICT (revolut_transaction_id, revolut_leg_id) DO UPDATE SET
            type = EXCLUDED.type,
            state = EXCLUDED.state,
            description = COALESCE(EXCLUDED.description, revolut_transactions.description),
            merchant_name = COALESCE(EXCLUDED.merchant_name, revolut_transactions.merchant_name),
            merchant_category = COALESCE(EXCLUDED.merchant_category, revolut_transactions.merchant_category),
            completed_at = EXCLUDED.completed_at,
            balance_after = COALESCE(EXCLUDED.balance_after, revolut_transactions.balance_after);
    END LOOP;

    RETURN jsonb_build_object('status', 'synced', 'legs', jsonb_array_length(p_transaction->'legs'));
END
$function$;

CREATE OR REPLACE FUNCTION public.sync_revolut_transactions(p_transactions JSONB)
RETURNS JSONB
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $function$
DECLARE
    results JSONB := '[]'::jsonb;
    item JSONB;
BEGIN
    IF jsonb_typeof(p_transactions) IS DISTINCT FROM 'array'
       OR jsonb_array_length(p_transactions) > 100 THEN
        RAISE EXCEPTION 'Invalid Revolut transaction batch';
    END IF;
    FOR item IN SELECT value FROM jsonb_array_elements(p_transactions)
    LOOP
        results := results || jsonb_build_array(public.sync_revolut_transaction(item));
    END LOOP;
    RETURN results;
END
$function$;

CREATE OR REPLACE FUNCTION public.revolut_balance_warnings(p_accounts TEXT[])
RETURNS JSONB
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $function$
DECLARE
    warnings JSONB;
BEGIN
    SELECT COALESCE(jsonb_agg(jsonb_build_object(
        'accountName', a.name, 'currency', a.currency,
        'reason', CASE
            WHEN a.balance IS NULL OR last_tx.id IS NULL OR last_tx.completed_at IS NULL
                 OR last_tx.balance_after IS NULL THEN 'unavailable'
            WHEN last_tx.same_timestamp > 1 THEN 'ambiguous'
            ELSE 'mismatch'
        END
    ) ORDER BY a.name, a.currency), '[]'::jsonb) INTO warnings
    FROM public.revolut_accounts a
    LEFT JOIN LATERAL (
        SELECT t.id, t.completed_at, t.balance_after,
               count(*) OVER (PARTITION BY t.completed_at) AS same_timestamp
        FROM public.revolut_transactions t
        WHERE t.revolut_account_id = a.revolut_account_id AND t.state = 'completed'
        ORDER BY t.completed_at DESC NULLS LAST, t.id DESC
        LIMIT 1
    ) last_tx ON true
    WHERE a.revolut_account_id = ANY(p_accounts)
      AND (a.balance IS NULL OR last_tx.id IS NULL OR last_tx.completed_at IS NULL
           OR last_tx.balance_after IS NULL
           OR last_tx.same_timestamp > 1 OR a.balance IS DISTINCT FROM last_tx.balance_after);
    RETURN warnings;
END
$function$;

REVOKE ALL ON FUNCTION public.sync_revolut_transaction(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.sync_revolut_transactions(JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.revolut_balance_warnings(TEXT[]) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.acquire_revolut_sync(UUID, JSONB) FROM PUBLIC;
REVOKE ALL ON FUNCTION public.save_revolut_sync(UUID, JSONB, BOOLEAN, BOOLEAN) FROM PUBLIC;
DO $grant$
BEGIN
    IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'service_role') THEN
        GRANT EXECUTE ON FUNCTION public.sync_revolut_transaction(JSONB) TO service_role;
        GRANT EXECUTE ON FUNCTION public.sync_revolut_transactions(JSONB) TO service_role;
        GRANT EXECUTE ON FUNCTION public.revolut_balance_warnings(TEXT[]) TO service_role;
        GRANT SELECT, INSERT, UPDATE, DELETE ON public.revolut_sync_progress TO service_role;
        GRANT EXECUTE ON FUNCTION public.acquire_revolut_sync(UUID, JSONB) TO service_role;
        GRANT EXECUTE ON FUNCTION public.save_revolut_sync(UUID, JSONB, BOOLEAN, BOOLEAN) TO service_role;
    END IF;
END
$grant$;

NOTIFY pgrst, 'reload schema';
