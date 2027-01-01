CREATE TABLE revolut_transactions (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(), revolut_transaction_id text NOT NULL UNIQUE,
    revolut_account_id text NOT NULL, type text NOT NULL, state text NOT NULL,
    amount numeric NOT NULL, currency text NOT NULL, description text, merchant_name text,
    merchant_category text, created_at timestamptz DEFAULT now(), completed_at timestamptz,
    balance_after numeric
);
CREATE TABLE revolut_accounts (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(), revolut_account_id text NOT NULL UNIQUE,
    name text NOT NULL, currency text NOT NULL, balance numeric, state text NOT NULL
);
CREATE TABLE dca_program (
    cutoff_day integer NOT NULL, transfer_cost_threshold_pct numeric NOT NULL,
    reconciliation_threshold_pct numeric NOT NULL DEFAULT 1,
    receivable_threshold_closings integer NOT NULL DEFAULT 3,
    annual_cost_budget_pct numeric NOT NULL DEFAULT 1,
    created_at timestamptz DEFAULT now()
);
INSERT INTO dca_program (cutoff_day, transfer_cost_threshold_pct) VALUES (25, 1);
CREATE TABLE profiles (id uuid PRIMARY KEY, full_name text, email text);
CREATE TABLE shareholder_compliance_info (
    user_id uuid PRIMARY KEY, first_name text, last_name text, certification_expires_at date
);
CREATE TABLE dca_subscriptions (user_id uuid, subscriber_status text, status text);
CREATE TABLE dca_unit_ledger (user_id uuid, units numeric);
CREATE TABLE dca_nav_monthly (
    period date PRIMARY KEY, status text NOT NULL, closing_date date,
    share_value numeric, fund_nav numeric, total_assets_gbp numeric, accrued_fees_gbp numeric,
    units_close numeric, fx_eur_gbp numeric, fx_usd_gbp numeric, reconciliation_gap_gbp numeric,
    anomaly_comment text, controls jsonb
);
CREATE TABLE dca_contributions (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(), user_id uuid, period date NOT NULL,
    expected_amount numeric NOT NULL DEFAULT 0, received_amount numeric NOT NULL DEFAULT 0,
    currency text NOT NULL, value_date date, fx_rate numeric, amount_gbp numeric,
    cutoff_group text, price_period date, status text NOT NULL, bank_reference text,
    receiving_account text, revolut_transaction_id text, notes text, matched_at timestamptz,
    share_value_used numeric, fractions numeric DEFAULT 0, created_at timestamptz DEFAULT now()
);
CREATE TABLE dca_charges (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(), period date NOT NULL, charge_date date,
    label text NOT NULL, category text, amount numeric NOT NULL, currency text NOT NULL,
    amount_gbp numeric, allocation text NOT NULL, counterparty text, related_party boolean DEFAULT false,
    receivable_status text NOT NULL, receivable_gbp numeric, opened_period date,
    decision text, notes text, created_by text, created_at timestamptz DEFAULT now()
);
CREATE TABLE dca_internal_flows (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(), period date NOT NULL, flow_date date,
    from_pocket text NOT NULL, to_pocket text NOT NULL, amount numeric NOT NULL, currency text NOT NULL,
    fx_rate numeric, amount_gbp numeric, fees numeric DEFAULT 0, fees_currency text, fees_gbp numeric DEFAULT 0,
    justification text, notes text, created_by text, created_at timestamptz DEFAULT now()
);
INSERT INTO dca_charges (id, label, amount, currency, allocation, receivable_status, charge_date, period)
VALUES ('00000000-0000-0000-0000-000000000007', 'Legacy A', 70, 'GBP', 'fund', 'not_applicable', '2026-01-01', '2026-01-01'),
       ('00000000-0000-0000-0000-000000000008', 'Legacy B', 70, 'GBP', 'fund', 'not_applicable', '2026-01-01', '2026-01-01');
