DO $dca$
BEGIN
IF to_regclass('public.dca_pockets') IS NULL THEN
    RETURN;
END IF;

DROP TRIGGER IF EXISTS trg_dca_nav_guard_published ON dca_nav_monthly;
DROP TABLE dca_distribution_log, dca_internal_flows, dca_charges, dca_unit_ledger,
    dca_pocket_valuations, dca_pockets;
DROP FUNCTION dca_guard_published_closing(), dca_guard_pocket_valuation(), dca_guard_unit_ledger();

DELETE FROM dca_contributions WHERE id::text LIKE 'd0ca0000-%';
DROP INDEX dca_contributions_external_id_idx, dca_contributions_period_idx;
ALTER TABLE dca_contributions
    DROP CONSTRAINT dca_contributions_status_check,
    DROP CONSTRAINT dca_contributions_cutoff_group_check,
    DROP COLUMN value_date, DROP COLUMN bank_reference, DROP COLUMN receiving_account,
    DROP COLUMN amount_gbp, DROP COLUMN fx_rate, DROP COLUMN cutoff_group, DROP COLUMN price_period;
UPDATE dca_contributions SET status = 'pending' WHERE status = 'expected';
ALTER TABLE dca_contributions ALTER COLUMN status SET DEFAULT 'pending';

DROP POLICY dca_nav_read_published ON dca_nav_monthly;
UPDATE dca_nav_monthly SET status = 'locked' WHERE status = 'published';
ALTER TABLE dca_nav_monthly
    DROP CONSTRAINT dca_nav_monthly_status_check,
    DROP CONSTRAINT dca_nav_monthly_method_check,
    DROP COLUMN closing_date, DROP COLUMN method, DROP COLUMN total_assets_gbp,
    DROP COLUMN opening_assets_gbp, DROP COLUMN management_fee_gbp, DROP COLUMN accrued_fees_gbp,
    DROP COLUMN fees_paid_gbp, DROP COLUMN subscription_liability_gbp, DROP COLUMN units_open,
    DROP COLUMN units_group_b, DROP COLUMN units_group_a, DROP COLUMN units_close,
    DROP COLUMN group_a_gbp, DROP COLUMN group_b_gbp, DROP COLUMN fx_eur_gbp, DROP COLUMN fx_usd_gbp,
    DROP COLUMN provisional, DROP COLUMN reconciliation_gap_gbp, DROP COLUMN anomaly_comment,
    DROP COLUMN document_reference, DROP COLUMN validated_at, DROP COLUMN validated_by,
    DROP COLUMN published_by, DROP COLUMN controls;
CREATE POLICY dca_nav_read_locked ON dca_nav_monthly FOR SELECT
    USING (status = 'locked' OR has_role(auth.uid(), 'admin'::app_role)
        OR has_role(auth.uid(), 'superadmin'::app_role));

ALTER TABLE dca_subscriptions
    DROP CONSTRAINT dca_subscriptions_subscriber_status_check,
    DROP CONSTRAINT dca_subscriptions_status_check,
    DROP COLUMN subscriber_status, DROP COLUMN entry_date, DROP COLUMN payment_currency;

ALTER TABLE shareholder_compliance_info
    DROP CONSTRAINT shareholder_compliance_certification_type_check,
    DROP COLUMN certification_type, DROP COLUMN certification_date,
    DROP COLUMN certification_expires_at;

ALTER TABLE dca_program
    DROP CONSTRAINT dca_program_cutoff_day_check,
    DROP COLUMN cutoff_day, DROP COLUMN restatement_threshold_pct,
    DROP COLUMN reconciliation_threshold_pct, DROP COLUMN receivable_threshold_closings,
    DROP COLUMN transfer_cost_threshold_pct, DROP COLUMN annual_cost_budget_pct,
    DROP COLUMN payment_reminder_days, DROP COLUMN lockup_years, DROP COLUMN conversion_ratio;
END
$dca$;
