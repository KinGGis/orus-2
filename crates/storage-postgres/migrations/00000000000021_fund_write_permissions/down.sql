DO $migration$
DECLARE
    entry record;
    operation text;
BEGIN
    FOR entry IN
        SELECT tablename FROM pg_policies
        WHERE schemaname = 'public' AND policyname LIKE 'orus_fund_write_%'
        GROUP BY tablename
    LOOP
        FOREACH operation IN ARRAY ARRAY['insert', 'update', 'delete'] LOOP
            EXECUTE format('DROP POLICY IF EXISTS %I ON public.%I', 'orus_fund_write_' || operation, entry.tablename);
            EXECUTE format('DROP POLICY IF EXISTS %I ON public.%I', 'orus_fund_write_' || operation || '_grant', entry.tablename);
        END LOOP;
    END LOOP;
END
$migration$;
DO $migration$
DECLARE
    entry record;
BEGIN
    IF to_regclass('public.orus_fund_write_saved_function_grants') IS NOT NULL THEN
        FOR entry IN SELECT * FROM public.orus_fund_write_saved_function_grants LOOP
            IF to_regprocedure(entry.function_signature) IS NOT NULL THEN
                EXECUTE format('GRANT EXECUTE ON FUNCTION %s TO %s%s', entry.function_signature,
                    CASE WHEN entry.grantee = 'PUBLIC' THEN 'PUBLIC' ELSE quote_ident(entry.grantee) END,
                    CASE WHEN entry.grantable THEN ' WITH GRANT OPTION' ELSE '' END);
            END IF;
        END LOOP;
    END IF;
END
$migration$;
DROP TABLE IF EXISTS public.orus_fund_write_saved_function_grants;
DO $migration$
DECLARE
    entry record;
BEGIN
    IF to_regclass('public.orus_fund_write_saved_table_grants') IS NOT NULL THEN
        FOR entry IN SELECT * FROM public.orus_fund_write_saved_table_grants LOOP
            IF to_regclass(format('public.%I', entry.table_name)) IS NOT NULL THEN
                EXECUTE format('GRANT %s ON public.%I TO %s%s', entry.privilege, entry.table_name,
                    CASE WHEN entry.grantee = 'PUBLIC' THEN 'PUBLIC' ELSE quote_ident(entry.grantee) END,
                    CASE WHEN entry.grantable THEN ' WITH GRANT OPTION' ELSE '' END);
            END IF;
        END LOOP;
    END IF;
END
$migration$;
DROP TABLE IF EXISTS public.orus_fund_write_saved_table_grants;
DO $migration$
BEGIN
    IF to_regprocedure('public.registry_has_perm(text)') IS NOT NULL THEN
        EXECUTE $function$
            CREATE OR REPLACE FUNCTION public.registry_has_perm(_action text)
            RETURNS boolean LANGUAGE sql STABLE SECURITY DEFINER SET search_path = public
            AS $body$
                SELECT public.has_role(auth.uid(), 'superadmin')
                    OR public.has_permission(auth.uid(), 'registry', _action)
            $body$
        $function$;
    END IF;
END
$migration$;
DROP FUNCTION IF EXISTS public.orus_can_write(text, text);
