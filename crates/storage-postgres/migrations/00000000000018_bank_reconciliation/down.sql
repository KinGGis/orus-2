DO $rollback$
BEGIN
    IF to_regclass('public.bank_reconciliation_events') IS NULL THEN
        RETURN;
    END IF;
    IF EXISTS (SELECT 1 FROM public.bank_reconciliation_events)
       OR EXISTS (SELECT 1 FROM public.bank_receivable_resolutions) THEN
        RAISE EXCEPTION 'Cannot remove reconciliation events without losing audit history';
    END IF;
    DROP TRIGGER bank_reconciliation_charge_target ON public.dca_charges;
    DROP TRIGGER bank_reconciliation_flow_target ON public.dca_internal_flows;
    DROP TRIGGER bank_reconciliation_payment_target ON public.dca_contributions;
    DROP TRIGGER protect_bank_charge ON public.dca_charges;
    DROP TRIGGER protect_bank_flow ON public.dca_internal_flows;
    DROP TRIGGER protect_bank_payment ON public.dca_contributions;
    DROP TRIGGER protect_reconciled_bank_transaction ON public.revolut_transactions;
    ALTER TABLE public.dca_charges DROP COLUMN bank_link_required;
    ALTER TABLE public.dca_internal_flows DROP COLUMN bank_link_required;
    ALTER TABLE public.dca_contributions DROP COLUMN bank_link_required;
    DROP TABLE public.bank_receivable_resolutions;
    DROP TABLE IF EXISTS public.bank_reconciliation_events;
END
$rollback$;
DROP FUNCTION IF EXISTS public.check_bank_reconciliation_target();
DROP FUNCTION IF EXISTS public.protect_bank_reconciliation_target();
DROP FUNCTION IF EXISTS public.protect_reconciled_bank_transaction();
DROP FUNCTION IF EXISTS public.validate_bank_receivable_resolution();
DROP FUNCTION IF EXISTS public.bank_receivable_value(UUID, DATE);
DROP FUNCTION IF EXISTS public.validate_bank_reconciliation_event();
