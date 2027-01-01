DO $migration$
BEGIN
    IF to_regclass('public.cash_positions') IS NOT NULL THEN
        CREATE UNIQUE INDEX cash_positions_revolut_account_unique
            ON public.cash_positions (revolut_account_id);
    END IF;
END
$migration$;

CREATE OR REPLACE FUNCTION public.orus_reference_rate(
    p_from TEXT, p_to TEXT, p_date DATE
) RETURNS TABLE(rate NUMERIC, rate_date DATE, source TEXT)
LANGUAGE sql STABLE
AS $function$
    SELECT CASE WHEN a.instrument_symbol = upper(p_from) THEN q.close ELSE 1 / q.close END,
           q.day, q.source
    FROM public.wf_assets a
    JOIN public.wf_quotes q ON q.asset_id = a.id
    WHERE a.kind = 'FX' AND q.close > 0
      AND q.day BETWEEN p_date - 7 AND p_date
      AND ((a.instrument_symbol = upper(p_from) AND a.quote_ccy = upper(p_to))
        OR (a.instrument_symbol = upper(p_to) AND a.quote_ccy = upper(p_from)))
    ORDER BY q.day DESC, q.timestamp DESC NULLS LAST,
             CASE WHEN a.instrument_symbol = upper(p_from) THEN 0 ELSE 1 END
    LIMIT 1
$function$;

NOTIFY pgrst, 'reload schema';
