-- DCA programme P3 (DFC-DCA-002 §3.1): investor portal. Sign-in and
-- invitations stay those of Orus (Supabase); these tables hold the programme
-- documents (NAV closings and statements deposited by the managing agent),
-- the investor preferences, the support requests, the FAQ and the portal audit.
-- Databases without the DCA module skip it.

DO $dca$
BEGIN
IF to_regclass('public.dca_program') IS NULL OR to_regclass('public.profiles') IS NULL THEN
    RETURN;
END IF;

-- Programme documents. user_id NULL: for every certified subscriber (NAV
-- closing); set: personal (statement). Served only by the API.
CREATE TABLE dca_documents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    document_type TEXT NOT NULL,
    period DATE,
    user_id UUID REFERENCES profiles(id) ON DELETE CASCADE,
    title TEXT NOT NULL,
    reference TEXT,
    file_name TEXT NOT NULL,
    mime_type TEXT NOT NULL DEFAULT 'application/pdf',
    size_bytes INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    content BYTEA NOT NULL,
    published BOOLEAN NOT NULL DEFAULT true,
    uploaded_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT dca_documents_type_check CHECK (document_type IN ('nav_closing', 'statement', 'other'))
);
CREATE INDEX dca_documents_period_idx ON dca_documents (period DESC);
CREATE INDEX dca_documents_user_idx ON dca_documents (user_id);

CREATE TABLE dca_investor_preferences (
    user_id UUID PRIMARY KEY REFERENCES profiles(id) ON DELETE CASCADE,
    language TEXT NOT NULL DEFAULT 'fr',
    notification_frequency TEXT NOT NULL DEFAULT 'monthly',
    channel_email BOOLEAN NOT NULL DEFAULT true,
    channel_sms BOOLEAN NOT NULL DEFAULT false,
    document_delivery TEXT NOT NULL DEFAULT 'email',
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT dca_investor_preferences_language_check CHECK (language IN ('fr', 'en')),
    CONSTRAINT dca_investor_preferences_frequency_check
        CHECK (notification_frequency IN ('monthly', 'quarterly', 'none')),
    CONSTRAINT dca_investor_preferences_delivery_check CHECK (document_delivery IN ('email', 'portal'))
);

CREATE TABLE dca_support_requests (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
    subject TEXT NOT NULL,
    message TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'open',
    response TEXT,
    responded_by TEXT,
    responded_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT dca_support_requests_subject_check
        CHECK (subject IN ('payment_not_credited', 'portal_access', 'general', 'other')),
    CONSTRAINT dca_support_requests_status_check CHECK (status IN ('open', 'answered', 'closed'))
);
CREATE INDEX dca_support_requests_user_idx ON dca_support_requests (user_id, created_at DESC);

CREATE TABLE dca_faq (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    question TEXT NOT NULL,
    answer TEXT NOT NULL,
    sort_order INTEGER NOT NULL DEFAULT 0,
    published BOOLEAN NOT NULL DEFAULT true,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE dca_portal_audit (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID,
    action TEXT NOT NULL,
    metadata JSONB,
    ip_address TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT dca_portal_audit_action_check CHECK (action IN
        ('view_dashboard', 'download_document', 'change_prefs', 'contact_support'))
);
CREATE INDEX dca_portal_audit_created_idx ON dca_portal_audit (created_at DESC);

CREATE TRIGGER trg_dca_support_requests_updated BEFORE UPDATE ON dca_support_requests
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();
CREATE TRIGGER trg_dca_faq_updated BEFORE UPDATE ON dca_faq
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

ALTER TABLE dca_documents ENABLE ROW LEVEL SECURITY;
ALTER TABLE dca_investor_preferences ENABLE ROW LEVEL SECURITY;
ALTER TABLE dca_support_requests ENABLE ROW LEVEL SECURITY;
ALTER TABLE dca_faq ENABLE ROW LEVEL SECURITY;
ALTER TABLE dca_portal_audit ENABLE ROW LEVEL SECURITY;
CREATE POLICY dca_documents_admin ON dca_documents FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_investor_preferences_admin ON dca_investor_preferences FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_investor_preferences_own ON dca_investor_preferences FOR ALL
    USING (user_id = auth.uid()) WITH CHECK (user_id = auth.uid());
CREATE POLICY dca_support_requests_admin ON dca_support_requests FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_support_requests_own_read ON dca_support_requests FOR SELECT USING (user_id = auth.uid());
CREATE POLICY dca_faq_admin ON dca_faq FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY dca_faq_read ON dca_faq FOR SELECT USING (published);
CREATE POLICY dca_portal_audit_admin ON dca_portal_audit FOR SELECT
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
END
$dca$;