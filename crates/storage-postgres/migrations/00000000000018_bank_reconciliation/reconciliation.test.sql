-- Run only against a disposable PostgreSQL database with migration 18 applied.
BEGIN;
DO $test$
DECLARE
    outgoing UUID := gen_random_uuid();
    incoming UUID := gen_random_uuid();
    payment_bank UUID := gen_random_uuid();
    expense_a UUID := gen_random_uuid();
    expense_b UUID := gen_random_uuid();
    payment UUID := gen_random_uuid();
    allocation UUID;
    reimbursement UUID;
    waiver UUID;
    rejected BOOLEAN;
BEGIN
    INSERT INTO public.revolut_transactions
        (id, revolut_transaction_id, revolut_leg_id, revolut_account_id, type, state, amount, currency, completed_at)
    VALUES (outgoing, 'test-outgoing', 'leg', 'account', 'transfer', 'completed', -100, 'GBP', '2026-01-01'),
           (incoming, 'test-incoming', 'leg', 'account', 'transfer', 'completed', 100, 'GBP', '2026-01-10'),
           (payment_bank, 'test-payment', 'leg', 'account', 'transfer', 'completed', 100, 'GBP', '2026-01-10');
    INSERT INTO public.dca_charges (id, label, amount, currency, allocation, receivable_gbp, receivable_status, charge_date, period)
    VALUES (expense_a, 'A', 60, 'GBP', 'reinvoiced', 60, 'open', '2026-01-01', '2026-01-01'),
           (expense_b, 'B', 40, 'GBP', 'fund', NULL, 'not_applicable', '2026-01-01', '2026-01-01');
    INSERT INTO public.dca_contributions (id, period, status, received_amount, currency)
    VALUES (payment, '2026-01-01', 'unmatched', 100, 'GBP');

    INSERT INTO public.bank_reconciliation_events
        (transaction_id, kind, charge_id, amount, amount_gbp, actor)
    VALUES (outgoing, 'charge_debit', expense_a, 60, 60, 'test')
    RETURNING id INTO allocation;
    INSERT INTO public.bank_reconciliation_events
        (transaction_id, kind, charge_id, amount, amount_gbp, actor)
    VALUES (outgoing, 'charge_debit', expense_b, 40, 40, 'test');
    INSERT INTO public.bank_reconciliation_events
        (transaction_id, kind, payment_id, amount, amount_gbp, actor)
    VALUES (payment_bank, 'dca_payment', payment, 100, 100, 'test');

    rejected := false;
    BEGIN
        INSERT INTO public.bank_reconciliation_events
            (transaction_id, kind, payment_id, amount, amount_gbp, actor)
        VALUES (outgoing, 'dca_payment', payment, 1, 1, 'test');
    EXCEPTION WHEN raise_exception THEN rejected := true;
    END;
    IF NOT rejected THEN RAISE EXCEPTION 'Incompatible allocation accepted'; END IF;

    rejected := false;
    BEGIN
        INSERT INTO public.bank_reconciliation_events
            (transaction_id, kind, charge_id, amount, amount_gbp, actor)
        VALUES (outgoing, 'charge_debit', expense_a, 1, 1, 'test');
    EXCEPTION WHEN raise_exception THEN rejected := true;
    END;
    IF NOT rejected THEN RAISE EXCEPTION 'Over-allocation accepted'; END IF;

    INSERT INTO public.bank_reconciliation_events
        (transaction_id, kind, charge_id, amount, amount_gbp, reverses_id, reason, actor)
    VALUES (outgoing, 'charge_debit', expense_a, 60, 60, allocation, 'correction', 'test');
    INSERT INTO public.bank_reconciliation_events
        (transaction_id, kind, charge_id, amount, amount_gbp, actor)
    VALUES (outgoing, 'charge_debit', expense_a, 60, 60, 'test');

    INSERT INTO public.bank_reconciliation_events
        (transaction_id, kind, charge_id, amount, amount_gbp, actor)
    VALUES (incoming, 'charge_reimbursement', expense_a, 30, 30, 'test')
    RETURNING id INTO reimbursement;
    IF public.bank_receivable_value(expense_a, '2026-01-11') <> 30 THEN
        RAISE EXCEPTION 'A partial reimbursement must reduce the asset';
    END IF;
    INSERT INTO public.bank_receivable_resolutions
        (charge_id, resolution, effective_date, amount_gbp, reason, actor)
    VALUES (expense_a, 'waived', '2026-01-11', 30, 'test waiver', 'test')
    RETURNING id INTO waiver;
    IF public.bank_receivable_value(expense_a, '2026-01-10') <> 30
       OR public.bank_receivable_value(expense_a, '2026-01-11') <> 0 THEN
        RAISE EXCEPTION 'A waiver must only affect the asset from its effective date';
    END IF;
    rejected := false;
    BEGIN
        INSERT INTO public.bank_reconciliation_events
            (transaction_id, kind, charge_id, amount, amount_gbp, actor)
        VALUES (incoming, 'charge_reimbursement', expense_a, 1, 1, 'test');
    EXCEPTION WHEN raise_exception THEN rejected := true;
    END;
    IF NOT rejected THEN RAISE EXCEPTION 'Reimbursement accepted after waiver'; END IF;
    INSERT INTO public.bank_receivable_resolutions
        (charge_id, resolution, effective_date, amount_gbp, reverses_id, reason, actor)
    VALUES (expense_a, 'waived', '2026-01-12', 30, waiver, 'test correction', 'test');
    IF public.bank_receivable_value(expense_a, '2026-01-12') <> 30 THEN
        RAISE EXCEPTION 'Reversing a waiver must restore the asset';
    END IF;
    INSERT INTO public.bank_reconciliation_events
        (transaction_id, kind, charge_id, amount, amount_gbp, actor)
    VALUES (incoming, 'charge_reimbursement', expense_a, 30, 30, 'test');
    rejected := false;
    BEGIN
        INSERT INTO public.bank_reconciliation_events
            (transaction_id, kind, charge_id, amount, amount_gbp, actor)
        VALUES (incoming, 'charge_reimbursement', expense_a, 1, 1, 'test');
    EXCEPTION WHEN raise_exception THEN rejected := true;
    END;
    IF NOT rejected THEN RAISE EXCEPTION 'Excess reimbursement accepted'; END IF;

    rejected := false;
    BEGIN
        INSERT INTO public.bank_reconciliation_events
            (transaction_id, kind, payment_id, amount, amount_gbp, actor)
        VALUES (incoming, 'dca_payment', payment, 1, 1, 'test');
    EXCEPTION WHEN raise_exception THEN rejected := true;
    END;
    IF NOT rejected THEN RAISE EXCEPTION 'Mixed categories accepted'; END IF;

    rejected := false;
    BEGIN
        UPDATE public.bank_reconciliation_events SET amount = 5 WHERE id = allocation;
    EXCEPTION WHEN raise_exception THEN rejected := true;
    END;
    IF NOT rejected THEN RAISE EXCEPTION 'Audit history was modified'; END IF;
    rejected := false;
    BEGIN
        UPDATE public.revolut_transactions SET completed_at = '2026-02-01' WHERE id = outgoing;
    EXCEPTION WHEN raise_exception THEN rejected := true;
    END;
    IF NOT rejected THEN RAISE EXCEPTION 'Reconciled bank date was modified'; END IF;
    IF public.bank_receivable_value(expense_a, '2026-01-05') <> 60
       OR public.bank_receivable_value(expense_a, '2026-01-11') <> 0 THEN
        RAISE EXCEPTION 'Historical receivable balance is incorrect';
    END IF;
    INSERT INTO public.bank_reconciliation_events
        (transaction_id, kind, charge_id, amount, amount_gbp, reverses_id, reason, actor)
    VALUES (incoming, 'charge_reimbursement', expense_a, 30, 30, reimbursement, 'dated correction', 'test');
    IF public.bank_receivable_value(expense_a, '2026-01-11') <> 0
       OR public.bank_receivable_value(expense_a, CURRENT_DATE) <> 30 THEN
        RAISE EXCEPTION 'A correction must preserve the earlier receivable value';
    END IF;
    INSERT INTO public.bank_reconciliation_events
        (transaction_id, kind, charge_id, amount, amount_gbp, actor)
    VALUES (incoming, 'charge_reimbursement', expense_a, 30, 30, 'test');
    IF public.bank_receivable_value(expense_a, CURRENT_DATE) <> 0 THEN
        RAISE EXCEPTION 'A replacement reimbursement must apply on the correction date';
    END IF;
    rejected := false;
    BEGIN
        INSERT INTO public.dca_charges (label, amount, currency, allocation, receivable_status, charge_date, period)
        VALUES ('Standalone', 1, 'GBP', 'fund', 'not_applicable', '2026-01-01', '2026-01-01');
        SET CONSTRAINTS ALL IMMEDIATE;
    EXCEPTION WHEN raise_exception THEN rejected := true;
    END;
    IF NOT rejected THEN RAISE EXCEPTION 'Standalone charge accepted'; END IF;
END
$test$;
SET CONSTRAINTS ALL IMMEDIATE;
ROLLBACK;
