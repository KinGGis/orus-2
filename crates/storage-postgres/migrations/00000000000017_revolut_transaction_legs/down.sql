DO $rollback$
BEGIN
    IF to_regclass('public.revolut_transactions') IS NULL THEN
        RETURN;
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.revolut_transactions
        GROUP BY revolut_transaction_id HAVING count(*) > 1
    ) THEN
        RAISE EXCEPTION 'Cannot revert Revolut legs without losing transaction rows';
    END IF;
    IF EXISTS (SELECT 1 FROM public.revolut_sync_progress) THEN
        RAISE EXCEPTION 'Cannot revert while a Revolut synchronization is incomplete';
    END IF;
    DROP INDEX IF EXISTS public.revolut_transactions_leg_key;
    DROP INDEX IF EXISTS public.revolut_transactions_unidentified_leg_key;
    ALTER TABLE public.revolut_transactions DROP COLUMN revolut_leg_id;
    ALTER TABLE public.revolut_transactions
        ADD CONSTRAINT revolut_transactions_revolut_transaction_id_key UNIQUE (revolut_transaction_id);
END
$rollback$;
DROP FUNCTION IF EXISTS public.sync_revolut_transactions(JSONB);
DROP FUNCTION IF EXISTS public.sync_revolut_transaction(JSONB);
DROP FUNCTION IF EXISTS public.revolut_balance_warnings(TEXT[]);
DROP FUNCTION IF EXISTS public.acquire_revolut_sync(UUID, JSONB);
DROP FUNCTION IF EXISTS public.save_revolut_sync(UUID, JSONB, BOOLEAN, BOOLEAN);
DROP TABLE IF EXISTS public.revolut_sync_progress;
NOTIFY pgrst, 'reload schema';
