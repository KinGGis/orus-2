-- Apply the role matrix to direct Supabase writes as well as server requests.
-- SECURITY DEFINER avoids recursive RLS on user_roles and role_permissions.
CREATE OR REPLACE FUNCTION public.orus_can_write(p_resource text, p_action text)
RETURNS boolean
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, public
AS $$
    SELECT EXISTS (
        SELECT 1
        FROM public.user_roles ur
        WHERE ur.user_id = auth.uid()
          AND (
              ur.role::text = 'superadmin'
              OR (
                  ur.role::text IN ('admin', 'portfolio_manager', 'trader')
                  AND EXISTS (
                      SELECT 1 FROM public.role_permissions rp
                      WHERE rp.role = ur.role AND rp.resource = p_resource
                        AND rp.action = p_action AND rp.allowed
                  )
              )
          )
    )
$$;
REVOKE ALL ON FUNCTION public.orus_can_write(text, text) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION public.orus_can_write(text, text) TO authenticated;

-- Maintenance RPCs run as their owner and bypass RLS.
-- Save their original grants so rollback restores exactly the previous access.
CREATE TABLE IF NOT EXISTS public.orus_fund_write_saved_function_grants (
    function_signature text NOT NULL,
    grantee text NOT NULL,
    grantable boolean NOT NULL,
    PRIMARY KEY (function_signature, grantee)
);
REVOKE ALL ON public.orus_fund_write_saved_function_grants FROM PUBLIC, anon, authenticated;

DO $migration$
DECLARE
    entry record;
BEGIN
    FOR entry IN
        SELECT p.oid, p.oid::regprocedure::text AS signature
        FROM pg_proc p JOIN pg_namespace n ON n.oid = p.pronamespace
        WHERE n.nspname = 'public' AND p.prosecdef AND p.proname IN (
            'backfill_asset_class_variations', 'calculate_daily_asset_class_variations',
            'cleanup_expired_pending_transactions', 'cleanup_stale_sync_logs',
            'consolidate_all_trades', 'consolidate_trades_to_position',
            'consolidate_trades_to_position_no_update', 'link_trades_to_positions',
            'rebuild_nav_history', 'rebuild_nav_history_book_value',
            'save_daily_nav_snapshot', 'trigger_exchange_rate_update'
        )
    LOOP
        INSERT INTO public.orus_fund_write_saved_function_grants
        SELECT entry.signature, CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE r.rolname END, a.is_grantable
        FROM pg_proc p
        CROSS JOIN LATERAL aclexplode(COALESCE(p.proacl, acldefault('f', p.proowner))) a
        LEFT JOIN pg_roles r ON r.oid = a.grantee
        WHERE p.oid = entry.oid AND a.privilege_type = 'EXECUTE'
          AND (a.grantee = 0 OR r.rolname IN ('anon', 'authenticated'))
        ON CONFLICT DO NOTHING;
        EXECUTE format('REVOKE EXECUTE ON FUNCTION %s FROM PUBLIC, anon, authenticated', entry.signature);
    END LOOP;
END
$migration$;

-- These backend-owned tables do not use RLS; deny direct data modifications.
CREATE TABLE IF NOT EXISTS public.orus_fund_write_saved_table_grants (
    table_name text NOT NULL,
    grantee text NOT NULL,
    privilege text NOT NULL,
    grantable boolean NOT NULL,
    PRIMARY KEY (table_name, grantee, privilege)
);
REVOKE ALL ON public.orus_fund_write_saved_table_grants FROM PUBLIC, anon, authenticated;

DO $migration$
DECLARE
    entry record;
BEGIN
    FOR entry IN
        SELECT c.oid, c.relname
        FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
        WHERE n.nspname = 'public' AND c.relkind = 'r' AND c.relname IN (
            '__diesel_schema_migrations', 'wf_activities_dedup_map',
            'wf_assets_dedup_backup', 'wf_assets_dedup_map', 'wf_broker_snapshot_metrics',
            'wf_broker_snapshots', 'wf_mcp_api_keys', 'wf_mcp_audit_log', 'wf_secrets'
        )
    LOOP
        INSERT INTO public.orus_fund_write_saved_table_grants
        SELECT entry.relname, CASE WHEN a.grantee = 0 THEN 'PUBLIC' ELSE r.rolname END,
            a.privilege_type, a.is_grantable
        FROM pg_class c
        CROSS JOIN LATERAL aclexplode(COALESCE(c.relacl, acldefault('r', c.relowner))) a
        LEFT JOIN pg_roles r ON r.oid = a.grantee
        WHERE c.oid = entry.oid AND a.privilege_type IN ('INSERT', 'UPDATE', 'DELETE', 'TRUNCATE')
          AND (a.grantee = 0 OR r.rolname IN ('anon', 'authenticated'))
        ON CONFLICT DO NOTHING;
        EXECUTE format('REVOKE INSERT, UPDATE, DELETE, TRUNCATE ON public.%I FROM PUBLIC, anon, authenticated', entry.relname);
    END LOOP;
END
$migration$;

-- Registry RPCs also call this helper as SECURITY DEFINER and bypass table RLS.
DO $migration$
BEGIN
    IF to_regprocedure('public.registry_has_perm(text)') IS NOT NULL THEN
        EXECUTE $function$
            CREATE OR REPLACE FUNCTION public.registry_has_perm(_action text)
            RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public
            AS $body$
                SELECT CASE
                    WHEN _action IN ('create', 'edit', 'delete', 'share')
                        THEN public.orus_can_write('registry', _action)
                    ELSE public.has_role(auth.uid(), 'superadmin')
                        OR public.has_permission(auth.uid(), 'registry', _action)
                END
            $body$
        $function$;
    END IF;
END
$migration$;

DO $migration$
DECLARE
    entry record;
    operation text;
    required_action text;
    predicate text;
    policy_name text;
BEGIN
    FOR entry IN
        SELECT * FROM (VALUES
            ('positions', 'positions', true),
            ('trades', 'positions', true),
            ('pending_transactions', 'positions', true),
            ('cash_positions', 'cash', true),
            ('coupon_history', 'debt', true),
            ('risk_events', 'risk', true),
            ('instruments', 'stocks', true),
            ('pe_companies', 'private-equity', true),
            ('pe_investments', 'private-equity', true),
            ('pe_financial_data', 'private-equity', true),
            ('pe_forecasts', 'private-equity', true),
            ('pe_scenarios', 'private-equity', true),
            ('pe_subfund_valuations', 'private-equity', false),
            ('accounting_entries', 'accounting', true),
            ('accounting_periods', 'accounting', true),
            ('accounting_reports', 'accounting', true),
            ('chart_of_accounts', 'accounting', true),
            ('asset_classes', 'settings', false),
            ('exchange_rates', 'cash', false),
            ('navs', 'positions', false),
            ('portfolio_summary', 'positions', false),
            ('daily_asset_class_variations', 'positions', false),
            ('daily_nav_snapshots', 'positions', false),
            ('daily_position_snapshots', 'positions', false),
            ('daily_tracking_alerts', 'positions', false),
            ('daily_tracking_config', 'settings', false),
            ('daily_update_log', 'positions', false),
            ('ibkr_connections', 'sync', false),
            ('ibkr_positions', 'sync', false),
            ('market_data_sync_config', 'sync', false),
            ('revolut_accounts', 'sync', false),
            ('revolut_auth_tokens', 'sync', false),
            ('revolut_sync_log', 'sync', false),
            ('revolut_transactions', 'sync', false),
            ('shareholder_participations', 'registry', true),
            ('report_configurations', 'reports', true),
            ('reports_history', 'reports', true),
            ('dca_program', 'dca', false),
            ('dca_contributions', 'dca', false),
            ('dca_charges', 'dca', false),
            ('dca_distribution_log', 'dca', false),
            ('dca_documents', 'dca', false),
            ('dca_faq', 'dca', false),
            ('dca_forecasts', 'dca', false),
            ('dca_internal_flows', 'dca', false),
            ('dca_monthly_reports', 'dca', false),
            ('dca_nav_monthly', 'dca', false),
            ('dca_residual_pool', 'dca', false),
            ('dca_settlement_batches', 'dca', false),
            ('dca_settlement_items', 'dca', false),
            ('dca_subscriptions', 'dca', false),
            ('dca_unit_ledger', 'dca', false),
            ('onboarding_ceo_requests', 'dca', false),
            ('onboarding_documents', 'dca', false),
            ('onboarding_files', 'dca', false),
            ('onboarding_steps', 'dca', false),
            ('user_roles', 'admin', false),
            ('user_invitations', 'admin', false),
            ('role_permissions', 'admin', false),
            ('wf_accounts', 'settings', false),
            ('wf_activities', 'positions', false),
            ('wf_assets', 'stocks', false),
            ('wf_quotes', 'stocks', false),
            ('wf_asset_taxonomy_assignments', 'positions', false),
            ('wf_taxonomies', 'settings', false),
            ('wf_taxonomy_categories', 'settings', false),
            ('wf_holdings_snapshots', 'positions', false),
            ('wf_daily_account_valuation', 'positions', false),
            ('wf_goals', 'settings', false),
            ('wf_goals_allocation', 'settings', false),
            ('wf_contribution_limits', 'settings', false),
            ('wf_revolut_accounts', 'sync', false),
            ('wf_revolut_auth_tokens', 'sync', false),
            ('wf_revolut_sync_log', 'sync', false),
            ('wf_revolut_transactions', 'sync', false)
        ) AS mappings(table_name, resource, grant_configured)
    LOOP
        IF to_regclass(format('public.%I', entry.table_name)) IS NULL THEN
            CONTINUE;
        END IF;
        FOREACH operation IN ARRAY ARRAY['INSERT', 'UPDATE', 'DELETE'] LOOP
            required_action := CASE
                WHEN entry.table_name IN ('user_roles', 'user_invitations') THEN 'manage-users'
                WHEN entry.table_name = 'role_permissions' THEN 'manage-permissions'
                WHEN entry.resource = 'settings' THEN 'edit'
                WHEN entry.resource = 'dca' THEN 'edit'
                WHEN entry.resource = 'reports' THEN 'generate'
                WHEN entry.table_name IN ('navs', 'portfolio_summary', 'daily_asset_class_variations',
                    'daily_nav_snapshots', 'daily_position_snapshots', 'daily_tracking_alerts',
                    'daily_update_log', 'wf_asset_taxonomy_assignments', 'wf_holdings_snapshots',
                    'wf_daily_account_valuation') THEN 'edit'
                WHEN entry.resource = 'sync' AND entry.table_name LIKE '%revolut%' THEN 'revolut'
                WHEN entry.resource = 'sync' AND entry.table_name LIKE '%ibkr%' THEN 'ibkr'
                WHEN entry.resource = 'sync' THEN 'market-data'
                WHEN operation = 'INSERT' THEN 'create'
                WHEN operation = 'UPDATE' THEN 'edit'
                ELSE 'delete'
            END;
            predicate := format('public.orus_can_write(%L, %L)', entry.resource, required_action);
            policy_name := 'orus_fund_write_' || lower(operation);
            EXECUTE format('DROP POLICY IF EXISTS %I ON public.%I', policy_name, entry.table_name);
            EXECUTE format('DROP POLICY IF EXISTS %I ON public.%I', policy_name || '_grant', entry.table_name);
            IF operation = 'INSERT' THEN
                EXECUTE format('CREATE POLICY %I ON public.%I AS RESTRICTIVE FOR INSERT TO authenticated WITH CHECK (%s)', policy_name, entry.table_name, predicate);
                IF entry.grant_configured THEN
                    EXECUTE format('CREATE POLICY %I ON public.%I FOR INSERT TO authenticated WITH CHECK (%s)', policy_name || '_grant', entry.table_name, predicate);
                END IF;
            ELSIF operation = 'UPDATE' THEN
                EXECUTE format('CREATE POLICY %I ON public.%I AS RESTRICTIVE FOR UPDATE TO authenticated USING (%s) WITH CHECK (%s)', policy_name, entry.table_name, predicate, predicate);
                IF entry.grant_configured THEN
                    EXECUTE format('CREATE POLICY %I ON public.%I FOR UPDATE TO authenticated USING (%s) WITH CHECK (%s)', policy_name || '_grant', entry.table_name, predicate, predicate);
                END IF;
            ELSE
                EXECUTE format('CREATE POLICY %I ON public.%I AS RESTRICTIVE FOR DELETE TO authenticated USING (%s)', policy_name, entry.table_name, predicate);
                IF entry.grant_configured THEN
                    EXECUTE format('CREATE POLICY %I ON public.%I FOR DELETE TO authenticated USING (%s)', policy_name || '_grant', entry.table_name, predicate);
                END IF;
            END IF;
        END LOOP;
    END LOOP;
END
$migration$;
