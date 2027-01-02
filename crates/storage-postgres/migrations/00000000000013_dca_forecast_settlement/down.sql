DO $dca$
BEGIN
IF to_regclass('public.dca_forecasts') IS NULL THEN
    RETURN;
END IF;

DROP TABLE dca_settlement_items, dca_settlement_batches, dca_forecasts;
DROP FUNCTION dca_guard_forecast();
ALTER TABLE dca_program
    DROP COLUMN dilution_alert_threshold_pct,
    DROP COLUMN destination_ticker,
    DROP COLUMN g0_limits;
IF to_regclass('public.role_permissions') IS NOT NULL THEN
    DELETE FROM role_permissions WHERE resource = 'dca';
END IF;
END
$dca$;
