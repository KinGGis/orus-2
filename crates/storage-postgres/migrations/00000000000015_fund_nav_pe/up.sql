-- The DCA programme is a capital contribution channel of the fund, not a
-- sub-fund: its closings are fund closings valued from the fund accounts, the
-- bank and the open receivables. The pockets and their valuations go away;
-- internal flows name the fund accounts in free text.
-- Adds the dated valuations of the private equity sub-fund (the startup stake
-- held by the initial shareholders).
-- Databases without the DCA module or the shareholder tables skip each part.

DO $fund$
BEGIN
IF to_regclass('public.dca_pockets') IS NOT NULL THEN
    ALTER TABLE dca_internal_flows DROP CONSTRAINT IF EXISTS dca_internal_flows_from_pocket_fkey;
    ALTER TABLE dca_internal_flows DROP CONSTRAINT IF EXISTS dca_internal_flows_to_pocket_fkey;
    DROP TABLE IF EXISTS dca_pocket_valuations;
    DROP FUNCTION IF EXISTS dca_guard_pocket_valuation();
    DROP TABLE dca_pockets;
END IF;

IF to_regclass('public.shareholder_participations') IS NOT NULL
   AND to_regclass('public.pe_subfund_valuations') IS NULL THEN
    CREATE TABLE pe_subfund_valuations (
        id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
        valuation_date DATE NOT NULL UNIQUE,
        value_gbp NUMERIC NOT NULL CHECK (value_gbp >= 0),
        notes TEXT,
        created_by UUID DEFAULT auth.uid(),
        created_at TIMESTAMPTZ NOT NULL DEFAULT now()
    );
    ALTER TABLE pe_subfund_valuations ENABLE ROW LEVEL SECURITY;
    CREATE POLICY pe_subfund_valuations_admin ON pe_subfund_valuations FOR ALL
        USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
        WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));

    -- The latest valuation sets the unit value of every participation:
    -- valuation / total shares.
    CREATE FUNCTION pe_apply_subfund_valuation() RETURNS trigger LANGUAGE plpgsql AS $pe$
    DECLARE
        total NUMERIC;
    BEGIN
        IF EXISTS (SELECT 1 FROM pe_subfund_valuations WHERE valuation_date > NEW.valuation_date) THEN
            RETURN NEW;
        END IF;
        SELECT sum(shares_count) INTO total FROM shareholder_participations;
        IF COALESCE(total, 0) = 0 THEN
            RAISE EXCEPTION 'No private equity shares to value';
        END IF;
        UPDATE shareholder_participations
           SET share_value = NEW.value_gbp / total,
               last_valuation_date = NEW.valuation_date,
               updated_at = now()
         WHERE id IS NOT NULL;
        RETURN NEW;
    END
    $pe$;
    CREATE TRIGGER trg_pe_apply_subfund_valuation
        AFTER INSERT OR UPDATE ON pe_subfund_valuations
        FOR EACH ROW EXECUTE FUNCTION pe_apply_subfund_valuation();
    -- Holders read the valuations like they read the participations.
    CREATE POLICY pe_subfund_valuations_read ON pe_subfund_valuations FOR SELECT
        TO authenticated USING (true);
    -- The initial contribution is the first valuation: the cost of the stake.
    INSERT INTO pe_subfund_valuations (valuation_date, value_gbp, notes, created_by)
    SELECT COALESCE(min(investment_date)::date, current_date), sum(total_value),
           'Apport initial des actionnaires', NULL
    FROM shareholder_participations
    HAVING count(*) > 0;
END IF;
END
$fund$;
