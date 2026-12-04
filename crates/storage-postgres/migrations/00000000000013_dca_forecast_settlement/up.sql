-- DCA programme P2 (DFC-DCA-002 §3.2.5 and §3.2.6): versioned forecasts, the
-- December 2027 settlement batches, their parameters, and the "dca" resource
-- of the admin permission matrix. Databases without the DCA module skip it.

DO $dca$
BEGIN
IF to_regclass('public.dca_program') IS NULL
   OR to_regclass('public.dca_pockets') IS NULL
   OR to_regclass('public.profiles') IS NULL THEN
    RETURN;
END IF;

-- Parameters still to be set by the programme (BR-33, DFC-PARAM-001).
ALTER TABLE dca_program
    ADD COLUMN dilution_alert_threshold_pct NUMERIC,
    ADD COLUMN destination_ticker TEXT,
    ADD COLUMN g0_limits JSONB NOT NULL DEFAULT
        '{"maxGrossLeverage":2,"maxGrossExposurePct":200,"concentrationSoftPct":10,"concentrationHardPct":11,"drawdownStopPct":-10}'::jsonb;

-- Forecasts: one row per computation, hypotheses kept for history (BR-FC-02).
CREATE TABLE dca_forecasts (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    base_period DATE,
    first_month DATE NOT NULL,
    horizon_months INTEGER NOT NULL,
    hypotheses JSONB NOT NULL,
    results JSONB NOT NULL,
    created_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX dca_forecasts_created_at_idx ON dca_forecasts (created_at DESC);

-- Settlement batches and their order lines (§3.2.6).
CREATE TABLE dca_settlement_batches (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    batch_name TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'planned',
    conversion_date DATE,
    ticker TEXT,
    price_period DATE,
    price_per_unit_gbp NUMERIC NOT NULL,
    execution_price_gbp NUMERIC,
    conversion_ratio NUMERIC,
    units_total NUMERIC NOT NULL DEFAULT 0,
    amount_gbp_total NUMERIC NOT NULL DEFAULT 0,
    cash_available_gbp NUMERIC,
    cash_need_gbp NUMERIC,
    nav_gbp NUMERIC,
    limit_checks JSONB,
    limits_checked_at TIMESTAMPTZ,
    approved_by TEXT,
    approved_at TIMESTAMPTZ,
    execution_started_at TIMESTAMPTZ,
    execution_completed_at TIMESTAMPTZ,
    notes TEXT,
    created_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT dca_settlement_batches_status_check CHECK (status IN
        ('planned', 'approved', 'execution_in_progress', 'completed', 'reversed'))
);

CREATE TABLE dca_settlement_items (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    batch_id UUID NOT NULL REFERENCES dca_settlement_batches(id) ON DELETE CASCADE,
    user_id UUID REFERENCES profiles(id),
    holder_name TEXT,
    units NUMERIC NOT NULL,
    amount_gbp NUMERIC NOT NULL,
    ticker TEXT,
    order_size NUMERIC,
    order_id TEXT,
    order_status TEXT,
    fill_price NUMERIC,
    fill_quantity NUMERIC,
    commission_gbp NUMERIC,
    filled_at TIMESTAMPTZ,
    confirmed BOOLEAN NOT NULL DEFAULT false,
    confirmed_by TEXT,
    confirmed_at TIMESTAMPTZ,
    notes TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT dca_settlement_items_order_status_check
        CHECK (order_status IS NULL OR order_status IN ('FILLED', 'PARTIAL', 'REJECTED'))
);
CREATE INDEX dca_settlement_items_batch_idx ON dca_settlement_items (batch_id);

CREATE TRIGGER trg_dca_settlement_batches_updated BEFORE UPDATE ON dca_settlement_batches
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();
CREATE TRIGGER trg_dca_settlement_items_updated BEFORE UPDATE ON dca_settlement_items
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

CREATE FUNCTION dca_guard_forecast() RETURNS trigger LANGUAGE plpgsql AS $fn$
BEGIN
    RAISE EXCEPTION 'Forecasts are immutable; compute a new one instead';
END
$fn$;
CREATE TRIGGER trg_dca_forecasts_guard BEFORE UPDATE OR DELETE ON dca_forecasts
    FOR EACH ROW EXECUTE FUNCTION dca_guard_forecast();

ALTER TABLE dca_forecasts ENABLE ROW LEVEL SECURITY;
ALTER TABLE dca_settlement_batches ENABLE ROW LEVEL SECURITY;
ALTER TABLE dca_settlement_items ENABLE ROW LEVEL SECURITY;
CREATE POLICY dca_forecasts_admin ON dca_forecasts FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_settlement_batches_admin ON dca_settlement_batches FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_settlement_items_admin ON dca_settlement_items FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_settlement_items_own_read ON dca_settlement_items FOR SELECT USING (user_id = auth.uid());

-- "Programme DCA" in the admin permission matrix; admins can change it there.
IF to_regclass('public.role_permissions') IS NOT NULL THEN
    INSERT INTO role_permissions (role, resource, action, allowed)
    SELECT r.role::app_role, 'dca', a.action, r.role IN ('superadmin', 'admin')
    FROM (VALUES ('superadmin'), ('admin'), ('portfolio_manager'), ('trader'), ('analyst'), ('viewer'))
        AS r(role)
    CROSS JOIN (VALUES ('view'), ('edit')) AS a(action)
    WHERE r.role IN (SELECT unnest(enum_range(NULL::app_role))::text)
    ON CONFLICT (role, resource, action) DO NOTHING;
END IF;
END
$dca$;
