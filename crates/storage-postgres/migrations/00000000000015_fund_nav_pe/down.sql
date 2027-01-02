-- Restores the empty pocket structure; the dropped valuations are not restored.
DROP TABLE IF EXISTS pe_subfund_valuations;
DROP FUNCTION IF EXISTS pe_apply_subfund_valuation();

DO $fund$
BEGIN
IF to_regclass('public.dca_nav_monthly') IS NULL OR to_regclass('public.dca_pockets') IS NOT NULL THEN
    RETURN;
END IF;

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

CREATE TRIGGER trg_dca_pockets_updated BEFORE UPDATE ON dca_pockets
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();
CREATE TRIGGER trg_dca_pocket_valuations_updated BEFORE UPDATE ON dca_pocket_valuations
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();
ALTER TABLE dca_pockets ENABLE ROW LEVEL SECURITY;
ALTER TABLE dca_pocket_valuations ENABLE ROW LEVEL SECURITY;
CREATE POLICY dca_pockets_admin ON dca_pockets FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_pocket_valuations_admin ON dca_pocket_valuations FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
END
$fund$;
