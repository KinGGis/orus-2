-- DCA programme module (DFC-DCA-001). Extends the dca_* tables already present
-- in the Orus database and adds pockets, valuations, the unit register, charges,
-- internal flows and the distribution log. Databases without the Orus
-- shareholder schema skip this migration.

DO $dca$
BEGIN
IF to_regclass('public.dca_program') IS NULL
   OR to_regclass('public.shareholder_compliance_info') IS NULL
   OR to_regclass('public.profiles') IS NULL THEN
    RETURN;
END IF;

-- Programme parameters (§11).
ALTER TABLE dca_program
    ADD COLUMN cutoff_day INTEGER NOT NULL DEFAULT 25,
    ADD COLUMN restatement_threshold_pct NUMERIC NOT NULL DEFAULT 0.5,
    ADD COLUMN reconciliation_threshold_pct NUMERIC NOT NULL DEFAULT 0.1,
    ADD COLUMN receivable_threshold_closings INTEGER NOT NULL DEFAULT 2,
    ADD COLUMN transfer_cost_threshold_pct NUMERIC NOT NULL DEFAULT 1,
    ADD COLUMN annual_cost_budget_pct NUMERIC NOT NULL DEFAULT 1.5,
    ADD COLUMN payment_reminder_days INTEGER NOT NULL DEFAULT 5,
    ADD COLUMN lockup_years INTEGER NOT NULL DEFAULT 3,
    ADD COLUMN conversion_ratio NUMERIC,
    ADD CONSTRAINT dca_program_cutoff_day_check CHECK (cutoff_day BETWEEN 1 AND 28);

-- Investor certification (BR-26, BR-27).
ALTER TABLE shareholder_compliance_info
    ADD COLUMN certification_type TEXT,
    ADD COLUMN certification_date DATE,
    ADD COLUMN certification_expires_at DATE,
    ADD CONSTRAINT shareholder_compliance_certification_type_check
        CHECK (certification_type IN ('hnw', 'sophisticated', 'existing_shareholder'));

-- Subscribers: one commitment per shareholder.
ALTER TABLE dca_subscriptions
    ADD COLUMN subscriber_status TEXT NOT NULL DEFAULT 'prospect',
    ADD COLUMN entry_date DATE,
    ADD COLUMN payment_currency TEXT NOT NULL DEFAULT 'GBP',
    ADD CONSTRAINT dca_subscriptions_subscriber_status_check
        CHECK (subscriber_status IN ('prospect', 'certified', 'active', 'suspended', 'exited')),
    ADD CONSTRAINT dca_subscriptions_status_check
        CHECK (status IN ('active', 'suspended', 'terminated'));

-- Payments. `period` is the closing that processes the payment.
ALTER TABLE dca_contributions DROP CONSTRAINT dca_contributions_user_id_period_key;
ALTER TABLE dca_contributions ALTER COLUMN user_id DROP NOT NULL;
UPDATE dca_contributions SET status = 'expected' WHERE status = 'pending';
ALTER TABLE dca_contributions ALTER COLUMN status SET DEFAULT 'expected';
ALTER TABLE dca_contributions
    ADD COLUMN value_date DATE,
    ADD COLUMN bank_reference TEXT,
    ADD COLUMN receiving_account TEXT,
    ADD COLUMN amount_gbp NUMERIC,
    ADD COLUMN fx_rate NUMERIC,
    ADD COLUMN cutoff_group TEXT,
    ADD COLUMN price_period DATE,
    ADD CONSTRAINT dca_contributions_status_check
        CHECK (status IN ('expected', 'cashed', 'unmatched', 'rejected', 'refunded')),
    ADD CONSTRAINT dca_contributions_cutoff_group_check CHECK (cutoff_group IN ('A', 'B'));
CREATE UNIQUE INDEX dca_contributions_external_id_idx
    ON dca_contributions (revolut_transaction_id) WHERE revolut_transaction_id IS NOT NULL;
CREATE INDEX dca_contributions_period_idx ON dca_contributions (period);

-- Monthly closings.
ALTER TABLE dca_nav_monthly
    ADD COLUMN closing_date DATE,
    ADD COLUMN method TEXT,
    ADD COLUMN total_assets_gbp NUMERIC,
    ADD COLUMN opening_assets_gbp NUMERIC,
    ADD COLUMN management_fee_gbp NUMERIC,
    ADD COLUMN accrued_fees_gbp NUMERIC,
    ADD COLUMN fees_paid_gbp NUMERIC NOT NULL DEFAULT 0,
    ADD COLUMN subscription_liability_gbp NUMERIC NOT NULL DEFAULT 0,
    ADD COLUMN units_open NUMERIC,
    ADD COLUMN units_group_b NUMERIC,
    ADD COLUMN units_group_a NUMERIC,
    ADD COLUMN units_close NUMERIC,
    ADD COLUMN group_a_gbp NUMERIC,
    ADD COLUMN group_b_gbp NUMERIC,
    ADD COLUMN fx_eur_gbp NUMERIC,
    ADD COLUMN fx_usd_gbp NUMERIC,
    ADD COLUMN provisional BOOLEAN NOT NULL DEFAULT false,
    ADD COLUMN reconciliation_gap_gbp NUMERIC,
    ADD COLUMN anomaly_comment TEXT,
    ADD COLUMN document_reference TEXT,
    ADD COLUMN validated_at TIMESTAMPTZ,
    ADD COLUMN validated_by TEXT,
    ADD COLUMN published_by TEXT,
    ADD COLUMN controls JSONB NOT NULL DEFAULT '{}'::jsonb;
COMMENT ON COLUMN dca_nav_monthly.locked_at IS 'Publication time of the closing';
UPDATE dca_nav_monthly SET status = 'published' WHERE status = 'locked';
ALTER TABLE dca_nav_monthly
    ADD CONSTRAINT dca_nav_monthly_status_check CHECK (status IN ('draft', 'validated', 'published')),
    ADD CONSTRAINT dca_nav_monthly_method_check CHECK (method IN ('initial', 'v1_liability', 'v2_capital'));
DROP POLICY dca_nav_read_locked ON dca_nav_monthly;
CREATE POLICY dca_nav_read_published ON dca_nav_monthly FOR SELECT
    USING (status = 'published' OR has_role(auth.uid(), 'admin'::app_role)
        OR has_role(auth.uid(), 'superadmin'::app_role));

-- Pockets of the operational portfolio (BR-01, BR-04).
CREATE TABLE dca_pockets (
    code TEXT PRIMARY KEY,
    label TEXT NOT NULL,
    native_currency TEXT NOT NULL DEFAULT 'GBP',
    valuation_source TEXT,
    source_quality TEXT NOT NULL DEFAULT 'secondary',
    in_operational_scope BOOLEAN NOT NULL DEFAULT true,
    account_ids TEXT[] NOT NULL DEFAULT '{}',
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT dca_pockets_source_quality_check
        CHECK (source_quality IN ('primary_auditable', 'primary_partial', 'secondary'))
);

CREATE TABLE dca_pocket_valuations (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    period DATE NOT NULL REFERENCES dca_nav_monthly(period),
    pocket_code TEXT NOT NULL REFERENCES dca_pockets(code),
    native_amount NUMERIC,
    fx_rate NUMERIC,
    value_gbp NUMERIC NOT NULL,
    quote_date DATE,
    source TEXT,
    source_quality TEXT NOT NULL DEFAULT 'secondary',
    limit_comment TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (period, pocket_code),
    CONSTRAINT dca_pocket_valuations_source_quality_check
        CHECK (source_quality IN ('primary_auditable', 'primary_partial', 'secondary'))
);

-- Unit register (BR-12): append-only, corrections are reversal entries.
CREATE TABLE dca_unit_ledger (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    period DATE NOT NULL REFERENCES dca_nav_monthly(period),
    user_id UUID REFERENCES profiles(id),
    payment_id UUID REFERENCES dca_contributions(id),
    direction TEXT NOT NULL DEFAULT 'creation',
    amount_gbp NUMERIC,
    price NUMERIC NOT NULL,
    units NUMERIC NOT NULL,
    reverses_id UUID REFERENCES dca_unit_ledger(id),
    reason TEXT,
    created_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT dca_unit_ledger_direction_check CHECK (direction IN ('creation', 'reversal')),
    CONSTRAINT dca_unit_ledger_reversal_check
        CHECK ((direction = 'reversal') = (reverses_id IS NOT NULL))
);
CREATE INDEX dca_unit_ledger_user_idx ON dca_unit_ledger (user_id);

CREATE TABLE dca_charges (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    period DATE NOT NULL,
    charge_date DATE,
    label TEXT NOT NULL,
    category TEXT,
    amount NUMERIC NOT NULL,
    currency TEXT NOT NULL DEFAULT 'GBP',
    amount_gbp NUMERIC,
    allocation TEXT NOT NULL DEFAULT 'fund',
    counterparty TEXT,
    related_party BOOLEAN NOT NULL DEFAULT false,
    receivable_status TEXT NOT NULL DEFAULT 'not_applicable',
    receivable_gbp NUMERIC,
    opened_period DATE,
    decision TEXT,
    notes TEXT,
    created_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT dca_charges_allocation_check CHECK (allocation IN ('fund', 'reinvoiced')),
    CONSTRAINT dca_charges_receivable_status_check
        CHECK (receivable_status IN ('not_applicable', 'open', 'settled', 'impaired'))
);

-- Transfers between pockets (BR-19): neutral on the NAV, recorded with their fees.
CREATE TABLE dca_internal_flows (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    period DATE NOT NULL,
    flow_date DATE,
    from_pocket TEXT NOT NULL REFERENCES dca_pockets(code),
    to_pocket TEXT NOT NULL REFERENCES dca_pockets(code),
    amount NUMERIC NOT NULL,
    currency TEXT NOT NULL,
    fx_rate NUMERIC,
    amount_gbp NUMERIC,
    fees NUMERIC NOT NULL DEFAULT 0,
    fees_currency TEXT,
    fees_gbp NUMERIC NOT NULL DEFAULT 0,
    justification TEXT,
    notes TEXT,
    created_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Distribution of programme documents (BR-26, AL-08).
CREATE TABLE dca_distribution_log (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES profiles(id),
    document_type TEXT NOT NULL,
    document_reference TEXT,
    period DATE,
    channel TEXT,
    certification_type TEXT,
    certification_expires_at DATE,
    distributed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    distributed_by TEXT,
    notes TEXT
);

CREATE TRIGGER trg_dca_pockets_updated BEFORE UPDATE ON dca_pockets
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();
CREATE TRIGGER trg_dca_pocket_valuations_updated BEFORE UPDATE ON dca_pocket_valuations
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();
CREATE TRIGGER trg_dca_charges_updated BEFORE UPDATE ON dca_charges
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();
CREATE TRIGGER trg_dca_internal_flows_updated BEFORE UPDATE ON dca_internal_flows
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

ALTER TABLE dca_pockets ENABLE ROW LEVEL SECURITY;
ALTER TABLE dca_pocket_valuations ENABLE ROW LEVEL SECURITY;
ALTER TABLE dca_unit_ledger ENABLE ROW LEVEL SECURITY;
ALTER TABLE dca_charges ENABLE ROW LEVEL SECURITY;
ALTER TABLE dca_internal_flows ENABLE ROW LEVEL SECURITY;
ALTER TABLE dca_distribution_log ENABLE ROW LEVEL SECURITY;
CREATE POLICY dca_pockets_admin ON dca_pockets FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_pocket_valuations_admin ON dca_pocket_valuations FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_unit_ledger_admin ON dca_unit_ledger FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_unit_ledger_own_read ON dca_unit_ledger FOR SELECT USING (user_id = auth.uid());
CREATE POLICY dca_charges_admin ON dca_charges FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_internal_flows_admin ON dca_internal_flows FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_distribution_log_admin ON dca_distribution_log FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_distribution_log_own_read ON dca_distribution_log FOR SELECT USING (user_id = auth.uid());

-- Seed: pockets, and the closings published as DFC-NAV-DCA-2026-001 to 003.
INSERT INTO dca_pockets (code, label, native_currency, valuation_source, source_quality, sort_order) VALUES
    ('equities', 'Actions', 'USD', 'IBKR', 'primary_auditable', 1),
    ('crypto', 'Crypto', 'USD', 'Wallets et plateformes', 'primary_partial', 2),
    ('private_debt', 'Dette privée', 'GBP', 'Plateformes de prêt', 'primary_partial', 3),
    ('crowd2fund', 'Crowd2fund', 'GBP', 'Crowd2fund', 'secondary', 4),
    ('treasury', 'Trésorerie bancaire', 'GBP', 'Relevés bancaires', 'primary_auditable', 5),
    ('receivables', 'Créances d''exploitation', 'GBP', 'Pièces comptables', 'secondary', 6);

INSERT INTO dca_nav_monthly (period, status) VALUES ('2026-07-01', 'published')
    ON CONFLICT (period) DO NOTHING;

UPDATE dca_nav_monthly AS n SET
    status = 'published',
    closing_date = (n.period + INTERVAL '1 month' - INTERVAL '1 day')::date,
    method = v.method,
    total_assets_gbp = v.total_assets,
    opening_assets_gbp = v.opening_assets,
    management_fee_gbp = v.fee,
    accrued_fees_gbp = v.accrued,
    subscription_liability_gbp = v.liability,
    fund_nav = v.nav,
    share_value = v.price,
    suggested_share_value = v.price,
    fund_return_pct = v.return_pct,
    units_open = v.units_open,
    units_group_b = v.units_b,
    units_group_a = v.units_a,
    units_close = v.units_close,
    group_a_gbp = v.group_a,
    group_b_gbp = v.group_b,
    fx_eur_gbp = v.fx_eur,
    fx_usd_gbp = v.fx_usd,
    gbp_eur_rate = round(1 / v.fx_eur, 6),
    document_reference = v.doc,
    locked_at = COALESCE(n.locked_at, now()),
    published_by = 'migration',
    notes = v.notes
FROM (VALUES
    ('2026-07-01'::date, 'initial', 3580.35, NULL::numeric, NULL::numeric, 0::numeric, 0::numeric,
        3580.35, 1000::numeric, NULL::numeric, 0::numeric, 0::numeric, 3.580350, 3.580350,
        0::numeric, 0::numeric, 0.85785, 0.74443, NULL::text,
        'Souscription initiale au prix de 1 000 GBP la part'),
    ('2026-08-01', 'v1_liability', 4031.93, 3580.35, 9.52, 9.52, 257.23,
        3765.18, 1051.62, 5.1620, 3.580350, 0, 0.244600, 3.824950,
        257.226, 0, 0.85742, 0.73806, 'DFC-NAV-DCA-2026-001',
        'Méthode historique (passif de souscription). Parts arrondies à 6 décimales, comme publié.'),
    ('2026-09-01', 'v1_liability', 4195.19, 4031.93, 10.28, 19.80, 256.24,
        3919.15, 1094.62, 4.0889, 3.824950, 0, 0, 3.824950,
        0, 0, 0.85413, 0.75390, 'DFC-NAV-DCA-2026-002',
        'Méthode historique (passif de souscription).'),
    ('2026-10-01', 'v2_capital', 4838.07, 5092.03, 12.41, 32.21, 0,
        4805.86, 980.96, -10.3835, 4.644263, 0.819313, 0.254872, 4.899135,
        250.02, 896.8365, 0.83340, 0.74682, 'DFC-NAV-DCA-2026-003',
        'Méthode capital (groupes A et B). Actif d''ouverture retraité à 5 092,03 GBP.')
) AS v(period, method, total_assets, opening_assets, fee, accrued, liability, nav, price, return_pct,
       units_open, units_b, units_a, units_close, group_a, group_b, fx_eur, fx_usd, doc, notes)
WHERE n.period = v.period;

INSERT INTO dca_pocket_valuations (period, pocket_code, value_gbp, source_quality, limit_comment)
SELECT v.period, v.pocket, v.value_gbp, p.source_quality, 'Reprise des arrêtés publiés'
FROM (VALUES
    ('2026-07-01'::date, 'equities', 1747.07), ('2026-07-01', 'crypto', 476.83),
    ('2026-07-01', 'private_debt', 1248.57), ('2026-07-01', 'crowd2fund', 113.97),
    ('2026-07-01', 'treasury', -6.09),
    ('2026-08-01', 'equities', 1886.01), ('2026-08-01', 'crypto', 517.22),
    ('2026-08-01', 'private_debt', 1263.04), ('2026-08-01', 'crowd2fund', 114.61),
    ('2026-08-01', 'treasury', 251.05),
    ('2026-09-01', 'equities', 2049.35), ('2026-09-01', 'crypto', 549.86),
    ('2026-09-01', 'private_debt', 1273.51), ('2026-09-01', 'crowd2fund', 115.22),
    ('2026-09-01', 'treasury', 97.53), ('2026-09-01', 'receivables', 109.72),
    ('2026-10-01', 'equities', 2102.60), ('2026-10-01', 'crypto', 556.74),
    ('2026-10-01', 'private_debt', 1257.24), ('2026-10-01', 'crowd2fund', 115.83),
    ('2026-10-01', 'treasury', 698.60), ('2026-10-01', 'receivables', 107.06)
) AS v(period, pocket, value_gbp)
JOIN dca_pockets p ON p.code = v.pocket;

-- Payments known from the closings; the holders are attributed later.
INSERT INTO dca_contributions (id, user_id, period, expected_amount, received_amount, currency,
    amount_gbp, fx_rate, cutoff_group, price_period, share_value_used, fractions, status, notes)
VALUES
    ('d0ca0000-0000-4000-8000-000000000801', NULL, '2026-08-01', 0, 300, 'EUR', 257.226, 0.85742,
        'A', '2026-08-01', 1051.62, 0.244600, 'unmatched',
        'Reprise arrêté DFC-NAV-DCA-2026-001. Date de valeur exacte inconnue (août 2026).'),
    ('d0ca0000-0000-4000-8000-000000000901', NULL, '2026-10-01', 0, 1050, 'EUR', 896.8365, 0.85413,
        'B', '2026-09-01', 1094.62, 0.819313, 'unmatched',
        'Reprise arrêté DFC-NAV-DCA-2026-003. Encaissé fin septembre après la date de coupure.'),
    ('d0ca0000-0000-4000-8000-000000001001', NULL, '2026-10-01', 0, 300, 'EUR', 250.02, 0.83340,
        'A', '2026-10-01', 980.96, 0.254872, 'unmatched',
        'Reprise arrêté DFC-NAV-DCA-2026-003. Date de valeur exacte inconnue (octobre 2026).');

INSERT INTO dca_unit_ledger (period, payment_id, amount_gbp, price, units, reason, created_by) VALUES
    ('2026-07-01', NULL, 3580.35, 1000, 3.580350, 'Souscription initiale', 'migration'),
    ('2026-08-01', 'd0ca0000-0000-4000-8000-000000000801', 257.226, 1051.62, 0.244600,
        'Arrêté DFC-NAV-DCA-2026-001', 'migration'),
    ('2026-10-01', 'd0ca0000-0000-4000-8000-000000000901', 896.8365, 1094.62, 0.819313,
        'Arrêté DFC-NAV-DCA-2026-003, groupe B', 'migration'),
    ('2026-10-01', 'd0ca0000-0000-4000-8000-000000001001', 250.02, 980.96, 0.254872,
        'Arrêté DFC-NAV-DCA-2026-003, groupe A', 'migration');

INSERT INTO dca_charges (period, label, category, amount, currency, amount_gbp, allocation,
    counterparty, related_party, receivable_status, receivable_gbp, opened_period, notes, created_by)
VALUES
    ('2026-09-01', 'Charges refacturées au gérant', 'refacturation', 128.46, 'EUR', 109.72,
        'reinvoiced', 'Gérant', true, 'open', 109.72, '2026-09-01',
        'Reprise arrêté DFC-NAV-DCA-2026-002. Date exacte inconnue.', 'migration'),
    ('2026-09-01', 'Charges du fonds', 'frais', 50.15, 'EUR', 42.83, 'fund',
        NULL, false, 'not_applicable', NULL, NULL,
        'Reprise arrêté DFC-NAV-DCA-2026-002. Date exacte inconnue.', 'migration'),
    ('2026-10-01', 'Charges du fonds', 'frais', 154.75, 'EUR', 128.97, 'fund',
        NULL, false, 'not_applicable', NULL, NULL,
        'Reprise arrêté DFC-NAV-DCA-2026-003. Date exacte inconnue.', 'migration');

INSERT INTO dca_internal_flows (period, from_pocket, to_pocket, amount, currency, fx_rate, amount_gbp,
    fees, fees_currency, fees_gbp, notes, created_by)
VALUES ('2026-10-01', 'treasury', 'equities', 500, 'USD', 0.74682, 373.41, 23.85, 'EUR', 19.88,
    'Reprise arrêté DFC-NAV-DCA-2026-003. Date exacte inconnue.', 'migration');

-- Published closings and their register are immutable (BR-12, BR-23, INV-5).
CREATE FUNCTION dca_guard_published_closing() RETURNS trigger LANGUAGE plpgsql AS $fn$
BEGIN
    IF OLD.status = 'published' THEN
        RAISE EXCEPTION 'Closing % is published and cannot be changed', OLD.period;
    END IF;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END
$fn$;
CREATE TRIGGER trg_dca_nav_guard_published BEFORE UPDATE OR DELETE ON dca_nav_monthly
    FOR EACH ROW EXECUTE FUNCTION dca_guard_published_closing();

CREATE FUNCTION dca_guard_pocket_valuation() RETURNS trigger LANGUAGE plpgsql AS $fn$
BEGIN
    IF EXISTS (SELECT 1 FROM dca_nav_monthly
               WHERE period = COALESCE(NEW.period, OLD.period) AND status = 'published')
       OR (TG_OP = 'UPDATE' AND EXISTS (SELECT 1 FROM dca_nav_monthly
               WHERE period = OLD.period AND status = 'published')) THEN
        RAISE EXCEPTION 'The valuations of a published closing cannot be changed';
    END IF;
    IF TG_OP = 'DELETE' THEN
        RETURN OLD;
    END IF;
    RETURN NEW;
END
$fn$;
CREATE TRIGGER trg_dca_pocket_valuations_guard BEFORE INSERT OR UPDATE OR DELETE ON dca_pocket_valuations
    FOR EACH ROW EXECUTE FUNCTION dca_guard_pocket_valuation();

-- Register lines only accept the attribution of a still unattributed line.
CREATE FUNCTION dca_guard_unit_ledger() RETURNS trigger LANGUAGE plpgsql AS $fn$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'Register lines cannot be deleted; record a reversal instead';
    END IF;
    IF OLD.user_id IS NULL AND NEW.user_id IS NOT NULL
       AND (to_jsonb(NEW) - 'user_id') = (to_jsonb(OLD) - 'user_id') THEN
        RETURN NEW;
    END IF;
    RAISE EXCEPTION 'Register lines are immutable; record a reversal instead';
END
$fn$;
CREATE TRIGGER trg_dca_unit_ledger_guard BEFORE UPDATE OR DELETE ON dca_unit_ledger
    FOR EACH ROW EXECUTE FUNCTION dca_guard_unit_ledger();
END
$dca$;
