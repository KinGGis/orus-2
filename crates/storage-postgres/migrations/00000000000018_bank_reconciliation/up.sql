-- The ledger is append-only. Old records are deliberately not matched here.
DO $migration$
BEGIN
    IF to_regclass('public.revolut_transactions') IS NULL
       OR to_regclass('public.dca_contributions') IS NULL
       OR to_regclass('public.dca_charges') IS NULL
       OR to_regclass('public.dca_internal_flows') IS NULL THEN
        RETURN;
    END IF;

    CREATE TABLE public.bank_reconciliation_events (
        id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
        transaction_id UUID NOT NULL REFERENCES public.revolut_transactions(id),
        kind TEXT NOT NULL CHECK (kind IN ('charge_debit', 'charge_reimbursement', 'internal_flow', 'dca_payment')),
        charge_id UUID REFERENCES public.dca_charges(id),
        flow_id UUID REFERENCES public.dca_internal_flows(id),
        payment_id UUID REFERENCES public.dca_contributions(id),
        amount NUMERIC NOT NULL CHECK (amount > 0),
        amount_gbp NUMERIC NOT NULL CHECK (amount_gbp > 0 AND amount_gbp = round(amount_gbp, 2)),
        fx_rate NUMERIC CHECK (fx_rate > 0),
        reverses_id UUID UNIQUE REFERENCES public.bank_reconciliation_events(id),
        replaces_id UUID UNIQUE REFERENCES public.bank_reconciliation_events(id),
        reason TEXT,
        actor TEXT NOT NULL CHECK (length(trim(actor)) > 0),
        effective_date DATE NOT NULL,
        created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
        CHECK (
            (kind IN ('charge_debit', 'charge_reimbursement') AND charge_id IS NOT NULL AND flow_id IS NULL AND payment_id IS NULL)
            OR (kind = 'internal_flow' AND flow_id IS NOT NULL AND charge_id IS NULL AND payment_id IS NULL)
            OR (kind = 'dca_payment' AND payment_id IS NOT NULL AND charge_id IS NULL AND flow_id IS NULL)
        ),
        CHECK (reverses_id IS NULL OR (replaces_id IS NULL AND length(trim(coalesce(reason, ''))) > 0))
    );
    CREATE INDEX bank_reconciliation_transaction_idx ON public.bank_reconciliation_events(transaction_id);
    CREATE INDEX bank_reconciliation_charge_idx ON public.bank_reconciliation_events(charge_id);
    CREATE INDEX bank_reconciliation_flow_idx ON public.bank_reconciliation_events(flow_id);
    CREATE INDEX bank_reconciliation_payment_idx ON public.bank_reconciliation_events(payment_id);
    ALTER TABLE public.bank_reconciliation_events ENABLE ROW LEVEL SECURITY;
    REVOKE ALL ON public.bank_reconciliation_events FROM PUBLIC;
    CREATE TABLE public.bank_receivable_resolutions (
        id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
        charge_id UUID NOT NULL REFERENCES public.dca_charges(id),
        resolution TEXT NOT NULL CHECK (resolution IN ('retained', 'waived')),
        effective_date DATE NOT NULL,
        amount_gbp NUMERIC NOT NULL CHECK (amount_gbp > 0),
        reverses_id UUID UNIQUE REFERENCES public.bank_receivable_resolutions(id),
        reason TEXT NOT NULL CHECK (length(trim(reason)) > 0),
        actor TEXT NOT NULL CHECK (length(trim(actor)) > 0),
        created_at TIMESTAMPTZ NOT NULL DEFAULT now()
    );
    CREATE INDEX bank_receivable_resolution_charge_idx ON public.bank_receivable_resolutions(charge_id);
    ALTER TABLE public.bank_receivable_resolutions ENABLE ROW LEVEL SECURITY;
    REVOKE ALL ON public.bank_receivable_resolutions FROM PUBLIC;
    ALTER TABLE public.dca_charges ADD COLUMN bank_link_required BOOLEAN NOT NULL DEFAULT false;
    ALTER TABLE public.dca_internal_flows ADD COLUMN bank_link_required BOOLEAN NOT NULL DEFAULT false;
    ALTER TABLE public.dca_contributions ADD COLUMN bank_link_required BOOLEAN NOT NULL DEFAULT false;
    ALTER TABLE public.dca_charges ALTER COLUMN bank_link_required SET DEFAULT true;
    ALTER TABLE public.dca_internal_flows ALTER COLUMN bank_link_required SET DEFAULT true;
    ALTER TABLE public.dca_contributions ALTER COLUMN bank_link_required SET DEFAULT true;
END
$migration$;

CREATE OR REPLACE FUNCTION public.validate_bank_reconciliation_event()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $function$
DECLARE
    bank RECORD;
    target RECORD;
    original RECORD;
    current_category TEXT;
    new_category TEXT;
    allocated NUMERIC;
    target_allocated NUMERIC;
    target_allocated_gbp NUMERIC;
BEGIN
    IF TG_OP <> 'INSERT' THEN
        RAISE EXCEPTION 'Reconciliation events are append-only';
    END IF;

    SELECT * INTO bank FROM public.revolut_transactions WHERE id = NEW.transaction_id FOR UPDATE;
    IF NOT FOUND OR bank.state <> 'completed' OR bank.revolut_leg_id IS NULL OR bank.completed_at IS NULL THEN
        RAISE EXCEPTION 'A completed, identified bank transaction is required';
    END IF;

    IF NEW.reverses_id IS NOT NULL THEN
        SELECT * INTO original FROM public.bank_reconciliation_events WHERE id = NEW.reverses_id;
        IF NOT FOUND OR original.reverses_id IS NOT NULL
           OR original.transaction_id IS DISTINCT FROM NEW.transaction_id
           OR original.kind IS DISTINCT FROM NEW.kind
           OR original.charge_id IS DISTINCT FROM NEW.charge_id
           OR original.flow_id IS DISTINCT FROM NEW.flow_id
           OR original.payment_id IS DISTINCT FROM NEW.payment_id
           OR original.amount IS DISTINCT FROM NEW.amount
           OR original.amount_gbp IS DISTINCT FROM NEW.amount_gbp
           OR original.fx_rate IS DISTINCT FROM NEW.fx_rate THEN
            RAISE EXCEPTION 'Reversal must reproduce an existing allocation';
        END IF;
        IF original.charge_id IS NOT NULL THEN
            PERFORM 1 FROM public.dca_charges WHERE id = original.charge_id FOR UPDATE;
        ELSIF original.flow_id IS NOT NULL THEN
            PERFORM 1 FROM public.dca_internal_flows WHERE id = original.flow_id FOR UPDATE;
        ELSE
            PERFORM 1 FROM public.dca_contributions WHERE id = original.payment_id FOR UPDATE;
        END IF;
        IF original.kind = 'charge_reimbursement' AND EXISTS (
            SELECT 1 FROM public.bank_receivable_resolutions d
            WHERE d.charge_id = original.charge_id AND d.reverses_id IS NULL
              AND NOT EXISTS (SELECT 1 FROM public.bank_receivable_resolutions r WHERE r.reverses_id = d.id)
        ) THEN
            RAISE EXCEPTION 'Reverse the receivable resolution before correcting a reimbursement';
        END IF;
        NEW.effective_date := (now() AT TIME ZONE 'UTC')::date;
        RETURN NEW;
    END IF;
    IF NEW.replaces_id IS NOT NULL THEN
        SELECT e.* INTO original FROM public.bank_reconciliation_events e
        WHERE e.id = NEW.replaces_id;
        IF NOT FOUND OR original.reverses_id IS NOT NULL
           OR original.transaction_id = NEW.transaction_id
           OR original.kind IS DISTINCT FROM NEW.kind
           OR original.charge_id IS DISTINCT FROM NEW.charge_id
           OR original.flow_id IS DISTINCT FROM NEW.flow_id
           OR original.payment_id IS DISTINCT FROM NEW.payment_id
           OR original.amount IS DISTINCT FROM NEW.amount
           OR original.amount_gbp IS DISTINCT FROM NEW.amount_gbp
           OR original.fx_rate IS DISTINCT FROM NEW.fx_rate
           OR NOT EXISTS (SELECT 1 FROM public.bank_reconciliation_events r WHERE r.reverses_id = original.id)
           OR NOT EXISTS (
               SELECT 1 FROM public.revolut_transactions previous
               WHERE previous.id = original.transaction_id
                 AND upper(previous.currency) = upper(bank.currency)
                 AND (previous.completed_at AT TIME ZONE 'UTC')::date = (bank.completed_at AT TIME ZONE 'UTC')::date
           ) THEN
            RAISE EXCEPTION 'Replacement must match a reversed allocation and its bank date and currency';
        END IF;
    END IF;
    SELECT GREATEST(
        (bank.completed_at AT TIME ZONE 'UTC')::date,
        COALESCE(max(e.effective_date), (bank.completed_at AT TIME ZONE 'UTC')::date)
    ) INTO NEW.effective_date
    FROM public.bank_reconciliation_events e
    WHERE e.transaction_id = NEW.transaction_id AND e.reverses_id IS NOT NULL;
    IF NEW.replaces_id IS NOT NULL THEN
        NEW.effective_date := GREATEST(NEW.effective_date, (now() AT TIME ZONE 'UTC')::date);
    END IF;

    IF (NEW.kind = 'charge_debit' AND bank.amount >= 0)
       OR (NEW.kind IN ('charge_reimbursement', 'dca_payment') AND bank.amount <= 0)
       OR (NEW.kind = 'internal_flow' AND bank.amount = 0) THEN
        RAISE EXCEPTION 'Bank transaction direction is incompatible with the allocation';
    END IF;
    IF upper(bank.currency) = 'GBP' AND NEW.amount_gbp <> NEW.amount THEN
        RAISE EXCEPTION 'A GBP allocation must have the same GBP amount';
    END IF;
    IF upper(bank.currency) <> 'GBP' AND NEW.fx_rate IS NOT NULL
       AND NEW.amount_gbp <> round(NEW.amount * NEW.fx_rate, 2) THEN
        RAISE EXCEPTION 'GBP amount and exchange rate are inconsistent';
    END IF;

    new_category := CASE WHEN NEW.kind LIKE 'charge_%' THEN 'charge' ELSE NEW.kind END;
    SELECT
        sum(e.amount),
        min(CASE WHEN e.kind LIKE 'charge_%' THEN 'charge' ELSE e.kind END)
    INTO allocated, current_category
    FROM public.bank_reconciliation_events e
    WHERE e.transaction_id = NEW.transaction_id AND e.reverses_id IS NULL
      AND NOT EXISTS (SELECT 1 FROM public.bank_reconciliation_events r WHERE r.reverses_id = e.id);
    IF current_category IS NOT NULL AND current_category <> new_category THEN
        RAISE EXCEPTION 'Bank transaction already allocated to another category';
    END IF;
    IF coalesce(allocated, 0) + NEW.amount > abs(bank.amount) THEN
        RAISE EXCEPTION 'Bank transaction allocation exceeds its amount';
    END IF;

    IF NEW.charge_id IS NOT NULL THEN
        SELECT amount, amount_gbp, currency, receivable_gbp, allocation, charge_date, period INTO target
        FROM public.dca_charges WHERE id = NEW.charge_id FOR UPDATE;
        IF NOT FOUND THEN RAISE EXCEPTION 'Charge not found'; END IF;
        IF NEW.kind = 'charge_debit' THEN
            IF upper(target.currency) <> upper(bank.currency) THEN
                RAISE EXCEPTION 'Charge and bank transaction currencies differ';
            END IF;
            SELECT coalesce(sum(e.amount), 0), coalesce(sum(e.amount_gbp), 0)
            INTO target_allocated, target_allocated_gbp
            FROM public.bank_reconciliation_events e
            WHERE e.charge_id = NEW.charge_id AND e.kind = NEW.kind AND e.reverses_id IS NULL
              AND NOT EXISTS (SELECT 1 FROM public.bank_reconciliation_events r WHERE r.reverses_id = e.id);
            IF target_allocated + NEW.amount > target.amount THEN
                RAISE EXCEPTION 'Allocation exceeds the charge amount';
            END IF;
            IF target_allocated + NEW.amount = target.amount AND target.amount_gbp IS NOT NULL
               AND round(target_allocated_gbp + NEW.amount_gbp, 2) <> round(target.amount_gbp, 2) THEN
                RAISE EXCEPTION 'Allocated GBP amounts do not match the charge';
            END IF;
        ELSE
            IF target.allocation <> 'reinvoiced' OR target.receivable_gbp IS NULL THEN
                RAISE EXCEPTION 'Charge has no receivable to reimburse';
            END IF;
            IF bank.completed_at IS NULL OR (bank.completed_at AT TIME ZONE 'UTC')::date < COALESCE(target.charge_date, target.period) THEN
                RAISE EXCEPTION 'Reimbursement cannot precede the charge';
            END IF;
            IF EXISTS (
                SELECT 1 FROM public.bank_receivable_resolutions d
                WHERE d.charge_id = NEW.charge_id AND d.resolution = 'waived' AND d.reverses_id IS NULL
                  AND NOT EXISTS (SELECT 1 FROM public.bank_receivable_resolutions r WHERE r.reverses_id = d.id)
            ) THEN
                RAISE EXCEPTION 'Reverse the waiver before adding a reimbursement';
            END IF;
            SELECT coalesce(sum(e.amount_gbp), 0) INTO target_allocated
            FROM public.bank_reconciliation_events e
            WHERE e.charge_id = NEW.charge_id AND e.kind = NEW.kind AND e.reverses_id IS NULL
              AND NOT EXISTS (SELECT 1 FROM public.bank_reconciliation_events r WHERE r.reverses_id = e.id);
            IF target_allocated + NEW.amount_gbp > target.receivable_gbp THEN
                RAISE EXCEPTION 'Reimbursements exceed the receivable';
            END IF;
        END IF;
    ELSIF NEW.flow_id IS NOT NULL THEN
        SELECT amount, amount_gbp, currency INTO target FROM public.dca_internal_flows WHERE id = NEW.flow_id FOR UPDATE;
        IF NOT FOUND OR upper(target.currency) <> upper(bank.currency) THEN
            RAISE EXCEPTION 'Flow not found or currency mismatch';
        END IF;
        SELECT coalesce(sum(e.amount), 0), coalesce(sum(e.amount_gbp), 0)
        INTO target_allocated, target_allocated_gbp
        FROM public.bank_reconciliation_events e
        WHERE e.flow_id = NEW.flow_id AND e.kind = NEW.kind AND e.reverses_id IS NULL
          AND NOT EXISTS (SELECT 1 FROM public.bank_reconciliation_events r WHERE r.reverses_id = e.id);
        IF target_allocated + NEW.amount > target.amount THEN
            RAISE EXCEPTION 'Allocation exceeds the flow amount';
        END IF;
        IF target_allocated + NEW.amount = target.amount AND target.amount_gbp IS NOT NULL
           AND round(target_allocated_gbp + NEW.amount_gbp, 2) <> round(target.amount_gbp, 2) THEN
            RAISE EXCEPTION 'Allocated GBP amounts do not match the flow';
        END IF;
    ELSE
        SELECT received_amount, amount_gbp, currency INTO target FROM public.dca_contributions WHERE id = NEW.payment_id FOR UPDATE;
        IF NOT FOUND OR upper(target.currency) <> upper(bank.currency) THEN
            RAISE EXCEPTION 'Payment not found or currency mismatch';
        END IF;
        SELECT coalesce(sum(e.amount), 0), coalesce(sum(e.amount_gbp), 0)
        INTO target_allocated, target_allocated_gbp
        FROM public.bank_reconciliation_events e
        WHERE e.payment_id = NEW.payment_id AND e.kind = NEW.kind AND e.reverses_id IS NULL
          AND NOT EXISTS (SELECT 1 FROM public.bank_reconciliation_events r WHERE r.reverses_id = e.id);
        IF target_allocated + NEW.amount > target.received_amount THEN
            RAISE EXCEPTION 'Allocation exceeds the payment amount';
        END IF;
        IF target_allocated + NEW.amount = target.received_amount AND target.amount_gbp IS NOT NULL
           AND round(target_allocated_gbp + NEW.amount_gbp, 2) <> round(target.amount_gbp, 2) THEN
            RAISE EXCEPTION 'Allocated GBP amounts do not match the payment';
        END IF;
    END IF;
    RETURN NEW;
END
$function$;

CREATE OR REPLACE FUNCTION public.validate_bank_receivable_resolution()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $function$
DECLARE
    charge RECORD;
    original RECORD;
    reimbursed NUMERIC;
BEGIN
    IF TG_OP <> 'INSERT' THEN RAISE EXCEPTION 'Receivable resolutions are append-only'; END IF;
    SELECT * INTO charge FROM public.dca_charges WHERE id = NEW.charge_id FOR UPDATE;
    IF NOT FOUND OR charge.allocation <> 'reinvoiced' OR charge.receivable_status <> 'open'
       OR charge.receivable_gbp IS NULL THEN
        RAISE EXCEPTION 'An open receivable is required';
    END IF;
    IF NEW.reverses_id IS NOT NULL THEN
        SELECT * INTO original FROM public.bank_receivable_resolutions WHERE id = NEW.reverses_id;
        IF NOT FOUND OR original.reverses_id IS NOT NULL
           OR original.charge_id IS DISTINCT FROM NEW.charge_id
           OR original.resolution IS DISTINCT FROM NEW.resolution
           OR original.amount_gbp IS DISTINCT FROM NEW.amount_gbp
           OR NEW.effective_date < original.effective_date THEN
            RAISE EXCEPTION 'Invalid reversal of receivable resolution';
        END IF;
        RETURN NEW;
    END IF;
    IF EXISTS (
        SELECT 1 FROM public.bank_receivable_resolutions d
        WHERE d.charge_id = NEW.charge_id AND d.reverses_id IS NULL
          AND NOT EXISTS (SELECT 1 FROM public.bank_receivable_resolutions r WHERE r.reverses_id = d.id)
    ) THEN
        RAISE EXCEPTION 'This receivable already has a resolution';
    END IF;
    IF NEW.effective_date < COALESCE(charge.charge_date, charge.opened_period, charge.period)
       OR NEW.effective_date > CURRENT_DATE THEN
        RAISE EXCEPTION 'Invalid resolution date';
    END IF;
    IF NEW.resolution = 'waived' AND EXISTS (
        SELECT 1 FROM public.bank_reconciliation_events e
        WHERE e.charge_id = NEW.charge_id AND e.kind = 'charge_reimbursement'
          AND e.reverses_id IS NULL AND e.effective_date > NEW.effective_date
          AND NOT EXISTS (SELECT 1 FROM public.bank_reconciliation_events r WHERE r.reverses_id = e.id)
    ) THEN
        RAISE EXCEPTION 'A waiver cannot precede an existing reimbursement';
    END IF;
    SELECT COALESCE(sum(e.amount_gbp), 0) INTO reimbursed
    FROM public.bank_reconciliation_events e
    WHERE e.charge_id = NEW.charge_id AND e.kind = 'charge_reimbursement' AND e.reverses_id IS NULL
      AND e.effective_date <= NEW.effective_date
      AND NOT EXISTS (SELECT 1 FROM public.bank_reconciliation_events r
                      WHERE r.reverses_id = e.id AND r.effective_date <= NEW.effective_date);
    IF NEW.amount_gbp <> charge.receivable_gbp - reimbursed THEN
        RAISE EXCEPTION 'Resolution must use the remaining receivable amount';
    END IF;
    RETURN NEW;
END
$function$;

CREATE OR REPLACE FUNCTION public.bank_receivable_value(p_charge UUID, p_date DATE)
RETURNS NUMERIC
LANGUAGE plpgsql
STABLE
SET search_path = pg_catalog, public
AS $function$
DECLARE
    result NUMERIC;
BEGIN
    SELECT CASE
        WHEN ch.receivable_status <> 'open'
          OR COALESCE(ch.charge_date, ch.opened_period, ch.period) > p_date THEN 0
        ELSE GREATEST(0, COALESCE(ch.receivable_gbp, 0)
            - COALESCE((
                SELECT sum(e.amount_gbp) FROM public.bank_reconciliation_events e
                WHERE e.charge_id = ch.id AND e.kind = 'charge_reimbursement' AND e.reverses_id IS NULL
                  AND e.effective_date <= p_date
                  AND NOT EXISTS (SELECT 1 FROM public.bank_reconciliation_events r
                                  WHERE r.reverses_id = e.id AND r.effective_date <= p_date)
            ), 0)
            - COALESCE((
                SELECT sum(d.amount_gbp) FROM public.bank_receivable_resolutions d
                WHERE d.charge_id = ch.id AND d.resolution = 'waived' AND d.reverses_id IS NULL
                  AND d.effective_date <= p_date
                  AND NOT EXISTS (SELECT 1 FROM public.bank_receivable_resolutions r
                                  WHERE r.reverses_id = d.id AND r.effective_date <= p_date)
            ), 0))
        END INTO result
    FROM public.dca_charges ch WHERE ch.id = p_charge;
    RETURN result;
END
$function$;

CREATE OR REPLACE FUNCTION public.protect_bank_reconciliation_target()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $function$
BEGIN
    IF TG_OP = 'DELETE' THEN
        RAISE EXCEPTION 'Bank-related records cannot be deleted';
    END IF;
    IF TG_OP = 'INSERT' THEN
        NEW.bank_link_required := true;
        IF TG_TABLE_NAME = 'dca_charges' THEN
            IF (NEW.allocation = 'reinvoiced' AND
                (NEW.receivable_status <> 'open' OR NEW.receivable_gbp IS NULL OR NEW.receivable_gbp <= 0))
               OR (NEW.allocation = 'fund' AND NEW.receivable_status <> 'not_applicable') THEN
                RAISE EXCEPTION 'Invalid initial receivable status';
            END IF;
        END IF;
    ELSE
        IF OLD.bank_link_required AND NOT NEW.bank_link_required THEN
            RAISE EXCEPTION 'Bank reconciliation cannot be disabled';
        END IF;
        IF TG_TABLE_NAME = 'dca_contributions' THEN
            IF EXISTS (SELECT 1 FROM public.bank_reconciliation_events e WHERE e.payment_id = OLD.id)
               AND (OLD.received_amount IS DISTINCT FROM NEW.received_amount
                    OR OLD.currency IS DISTINCT FROM NEW.currency
                    OR OLD.value_date IS DISTINCT FROM NEW.value_date
                    OR OLD.period IS DISTINCT FROM NEW.period
                    OR OLD.revolut_transaction_id IS DISTINCT FROM NEW.revolut_transaction_id
                    OR (OLD.amount_gbp IS NOT NULL AND OLD.amount_gbp IS DISTINCT FROM NEW.amount_gbp)
                    OR (OLD.fx_rate IS NOT NULL AND OLD.fx_rate IS DISTINCT FROM NEW.fx_rate)) THEN
                RAISE EXCEPTION 'A reconciled payment cannot change its bank details';
            END IF;
            IF OLD.received_amount IS DISTINCT FROM NEW.received_amount
               OR OLD.currency IS DISTINCT FROM NEW.currency
               OR OLD.value_date IS DISTINCT FROM NEW.value_date
               OR (OLD.status NOT IN ('cashed', 'unmatched', 'refunded')
                   AND NEW.status IN ('cashed', 'unmatched', 'refunded')) THEN
                NEW.bank_link_required := true;
            END IF;
        ELSIF TG_TABLE_NAME = 'dca_charges' THEN
            IF OLD.receivable_status IS DISTINCT FROM NEW.receivable_status
               OR OLD.receivable_gbp IS DISTINCT FROM NEW.receivable_gbp
               OR OLD.allocation IS DISTINCT FROM NEW.allocation
               OR (EXISTS (SELECT 1 FROM public.bank_reconciliation_events e WHERE e.charge_id = OLD.id)
                   AND (OLD.amount IS DISTINCT FROM NEW.amount OR OLD.currency IS DISTINCT FROM NEW.currency
                        OR OLD.charge_date IS DISTINCT FROM NEW.charge_date
                        OR OLD.period IS DISTINCT FROM NEW.period
                        OR OLD.amount_gbp IS DISTINCT FROM NEW.amount_gbp)) THEN
                RAISE EXCEPTION 'Use a bank allocation or a dated decision to adjust this charge';
            END IF;
            IF OLD.amount IS DISTINCT FROM NEW.amount OR OLD.currency IS DISTINCT FROM NEW.currency
               OR OLD.charge_date IS DISTINCT FROM NEW.charge_date THEN
                NEW.bank_link_required := true;
            END IF;
        ELSIF TG_TABLE_NAME = 'dca_internal_flows' THEN
            IF EXISTS (SELECT 1 FROM public.bank_reconciliation_events e WHERE e.flow_id = OLD.id)
               AND (OLD.amount IS DISTINCT FROM NEW.amount OR OLD.currency IS DISTINCT FROM NEW.currency
                    OR OLD.flow_date IS DISTINCT FROM NEW.flow_date
                    OR OLD.period IS DISTINCT FROM NEW.period) THEN
                RAISE EXCEPTION 'A reconciled flow cannot change its bank details';
            END IF;
            IF OLD.amount IS DISTINCT FROM NEW.amount OR OLD.currency IS DISTINCT FROM NEW.currency
               OR OLD.flow_date IS DISTINCT FROM NEW.flow_date THEN
                NEW.bank_link_required := true;
            END IF;
        END IF;
    END IF;
    RETURN NEW;
END
$function$;

CREATE OR REPLACE FUNCTION public.protect_reconciled_bank_transaction()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $function$
BEGIN
    IF (OLD.amount IS DISTINCT FROM NEW.amount
        OR OLD.currency IS DISTINCT FROM NEW.currency
        OR OLD.state IS DISTINCT FROM NEW.state
        OR OLD.completed_at IS DISTINCT FROM NEW.completed_at
        OR OLD.revolut_transaction_id IS DISTINCT FROM NEW.revolut_transaction_id
        OR OLD.revolut_account_id IS DISTINCT FROM NEW.revolut_account_id
        OR OLD.revolut_leg_id IS DISTINCT FROM NEW.revolut_leg_id)
       AND EXISTS (SELECT 1 FROM public.bank_reconciliation_events e
                   WHERE e.transaction_id = OLD.id) THEN
        RAISE EXCEPTION 'Cannot alter a reconciled bank transaction';
    END IF;
    RETURN NEW;
END
$function$;

-- A new entry and its full allocation must commit together. Historical entries
-- remain available for manual matching without inventing their bank source.
CREATE OR REPLACE FUNCTION public.check_bank_reconciliation_target()
RETURNS TRIGGER
LANGUAGE plpgsql
SET search_path = pg_catalog, public
AS $function$
DECLARE
    target_id UUID;
    target_kind TEXT;
    required BOOLEAN;
    expected NUMERIC;
    allocated NUMERIC;
BEGIN
    IF TG_TABLE_NAME = 'bank_reconciliation_events' THEN
        target_kind := NEW.kind;
        target_id := COALESCE(NEW.charge_id, NEW.flow_id, NEW.payment_id);
    ELSIF TG_TABLE_NAME = 'dca_charges' THEN
        target_kind := 'charge_debit';
        target_id := NEW.id;
    ELSIF TG_TABLE_NAME = 'dca_internal_flows' THEN
        target_kind := 'internal_flow';
        target_id := NEW.id;
    ELSE
        target_kind := 'dca_payment';
        target_id := NEW.id;
    END IF;
    IF target_kind = 'charge_reimbursement' THEN RETURN NULL; END IF;
    IF target_kind = 'charge_debit' THEN
        SELECT bank_link_required, amount INTO required, expected
        FROM public.dca_charges WHERE id = target_id FOR UPDATE;
    ELSIF target_kind = 'internal_flow' THEN
        SELECT bank_link_required, amount INTO required, expected
        FROM public.dca_internal_flows WHERE id = target_id FOR UPDATE;
    ELSE
        SELECT bank_link_required, received_amount INTO required, expected
        FROM public.dca_contributions WHERE id = target_id FOR UPDATE;
    END IF;
    IF NOT COALESCE(required, false) THEN RETURN NULL; END IF;
    SELECT COALESCE(sum(e.amount), 0) INTO allocated
    FROM public.bank_reconciliation_events e
    WHERE e.kind = target_kind AND e.reverses_id IS NULL
      AND (e.charge_id = target_id OR e.flow_id = target_id OR e.payment_id = target_id)
      AND NOT EXISTS (SELECT 1 FROM public.bank_reconciliation_events r WHERE r.reverses_id = e.id);
    IF expected <= 0 OR allocated <> expected THEN
        RAISE EXCEPTION 'A new entry must be fully allocated to bank transactions';
    END IF;
    RETURN NULL;
END
$function$;

DO $trigger$
BEGIN
    IF to_regclass('public.bank_reconciliation_events') IS NOT NULL THEN
        CREATE TRIGGER validate_bank_reconciliation_event
            BEFORE INSERT OR UPDATE OR DELETE ON public.bank_reconciliation_events
            FOR EACH ROW EXECUTE FUNCTION public.validate_bank_reconciliation_event();
        CREATE TRIGGER validate_bank_receivable_resolution
            BEFORE INSERT OR UPDATE OR DELETE ON public.bank_receivable_resolutions
            FOR EACH ROW EXECUTE FUNCTION public.validate_bank_receivable_resolution();
        CREATE TRIGGER protect_bank_charge BEFORE INSERT OR UPDATE OR DELETE ON public.dca_charges
            FOR EACH ROW EXECUTE FUNCTION public.protect_bank_reconciliation_target();
        CREATE TRIGGER protect_bank_flow BEFORE INSERT OR UPDATE OR DELETE ON public.dca_internal_flows
            FOR EACH ROW EXECUTE FUNCTION public.protect_bank_reconciliation_target();
        CREATE TRIGGER protect_bank_payment BEFORE INSERT OR UPDATE OR DELETE ON public.dca_contributions
            FOR EACH ROW EXECUTE FUNCTION public.protect_bank_reconciliation_target();
        CREATE TRIGGER protect_reconciled_bank_transaction BEFORE UPDATE ON public.revolut_transactions
            FOR EACH ROW EXECUTE FUNCTION public.protect_reconciled_bank_transaction();
        CREATE CONSTRAINT TRIGGER bank_reconciliation_event_target
            AFTER INSERT ON public.bank_reconciliation_events DEFERRABLE INITIALLY DEFERRED
            FOR EACH ROW EXECUTE FUNCTION public.check_bank_reconciliation_target();
        CREATE CONSTRAINT TRIGGER bank_reconciliation_charge_target
            AFTER INSERT OR UPDATE ON public.dca_charges DEFERRABLE INITIALLY DEFERRED
            FOR EACH ROW EXECUTE FUNCTION public.check_bank_reconciliation_target();
        CREATE CONSTRAINT TRIGGER bank_reconciliation_flow_target
            AFTER INSERT OR UPDATE ON public.dca_internal_flows DEFERRABLE INITIALLY DEFERRED
            FOR EACH ROW EXECUTE FUNCTION public.check_bank_reconciliation_target();
        CREATE CONSTRAINT TRIGGER bank_reconciliation_payment_target
            AFTER INSERT OR UPDATE ON public.dca_contributions DEFERRABLE INITIALLY DEFERRED
            FOR EACH ROW EXECUTE FUNCTION public.check_bank_reconciliation_target();
        IF EXISTS (SELECT 1 FROM pg_roles WHERE rolname = 'service_role') THEN
            GRANT SELECT, INSERT ON public.bank_reconciliation_events TO service_role;
            GRANT SELECT, INSERT ON public.bank_receivable_resolutions TO service_role;
        END IF;
    END IF;
END
$trigger$;
