BEGIN;

INSERT INTO public.wf_assets (id, kind, instrument_symbol, quote_ccy)
VALUES ('00000000-0000-0000-0000-000000000001', 'FX', 'GBP', 'EUR'),
       ('00000000-0000-0000-0000-000000000002', 'FX', 'USD', 'GBP');
INSERT INTO public.wf_quotes (asset_id, day, timestamp, close, source)
VALUES ('00000000-0000-0000-0000-000000000001', '2026-12-28', '2026-12-28T00:00:00Z', 1.25, 'test'),
       ('00000000-0000-0000-0000-000000000001', '2026-12-31', '2026-12-31T00:00:00Z', 1.20, 'test'),
       ('00000000-0000-0000-0000-000000000002', '2026-12-30', '2026-12-30T00:00:00Z', 0.8, 'test');

DO $test$
DECLARE r RECORD;
BEGIN
    SELECT * INTO r FROM public.orus_reference_rate('EUR', 'GBP', '2026-12-30');
    IF r.rate <> 0.8 OR r.rate_date <> '2026-12-28'::date THEN
        RAISE EXCEPTION 'expected inverse historical quote, got %', row_to_json(r);
    END IF;
    SELECT * INTO r FROM public.orus_reference_rate('USD', 'GBP', '2026-12-30');
    IF r.rate <> 0.8 OR r.rate_date <> '2026-12-30'::date THEN
        RAISE EXCEPTION 'expected direct quote, got %', row_to_json(r);
    END IF;
    IF EXISTS (SELECT 1 FROM public.orus_reference_rate('EUR', 'GBP', '2027-01-15')) THEN
        RAISE EXCEPTION 'stale quotes must not be used';
    END IF;

    INSERT INTO public.cash_positions (revolut_account_id) VALUES ('account');
    INSERT INTO public.cash_positions (revolut_account_id) VALUES ('account')
        ON CONFLICT (revolut_account_id) DO UPDATE SET revolut_account_id = EXCLUDED.revolut_account_id;
    IF (SELECT count(*) FROM public.cash_positions WHERE revolut_account_id = 'account') <> 1 THEN
        RAISE EXCEPTION 'cash position was not updated in place';
    END IF;
END
$test$;

ROLLBACK;
