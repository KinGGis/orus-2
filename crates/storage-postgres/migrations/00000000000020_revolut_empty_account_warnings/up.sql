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
      AND (a.balance IS DISTINCT FROM 0 OR last_tx.id IS NOT NULL)
      AND (a.balance IS NULL OR last_tx.id IS NULL OR last_tx.completed_at IS NULL
           OR last_tx.balance_after IS NULL
           OR last_tx.same_timestamp > 1 OR a.balance IS DISTINCT FROM last_tx.balance_after);
    RETURN warnings;
END
$function$;
