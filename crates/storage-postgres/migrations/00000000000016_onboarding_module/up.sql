-- Shareholder onboarding module (DFC-ORUS-007). One file per investor, linked
-- to their Orus profile: the steps of its journey (DCA or outside DCA), the
-- actions awaiting the CEO, the documents (including counter-signatures) and
-- an append-only journal. The IRO agent writes the progress; counter-signature
-- requests and activation stay CEO acts, enforced by the API.
-- Databases without the DCA module skip it.

DO $onb$
BEGIN
IF to_regclass('public.dca_program') IS NULL OR to_regclass('public.profiles') IS NULL
   OR to_regclass('public.onboarding_files') IS NOT NULL THEN
    RETURN;
END IF;

CREATE TABLE onboarding_files (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL UNIQUE REFERENCES profiles(id),
    regime TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT 'EN_COURS',
    current_step TEXT,
    qualification TEXT NOT NULL DEFAULT 'NON_RENSEIGNE',
    -- The investor portal opens at activation.
    portal_access BOOLEAN NOT NULL DEFAULT false,
    -- Downstream formalities at House of Companies, set at activation.
    house_of_companies TEXT,
    activated_at TIMESTAMPTZ,
    activated_by TEXT,
    created_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT onboarding_files_regime_check CHECK (regime IN ('DCA', 'HORS_DCA')),
    CONSTRAINT onboarding_files_status_check CHECK (status IN ('EN_COURS', 'ACTIF')),
    CONSTRAINT onboarding_files_qualification_check
        CHECK (qualification IN ('QUALIFIE', 'NON_QUALIFIE', 'NON_RENSEIGNE')),
    CONSTRAINT onboarding_files_hoc_check CHECK (house_of_companies IN ('A_FAIRE', 'FAIT'))
);

CREATE TABLE onboarding_steps (
    file_id UUID NOT NULL REFERENCES onboarding_files(id),
    step_key TEXT NOT NULL,
    position INTEGER NOT NULL,
    status TEXT NOT NULL DEFAULT 'A_FAIRE',
    actor TEXT,
    note TEXT,
    updated_at TIMESTAMPTZ,
    PRIMARY KEY (file_id, step_key),
    CONSTRAINT onboarding_steps_status_check
        CHECK (status IN ('A_FAIRE', 'EN_COURS', 'FAIT', 'EN_ATTENTE_CEO', 'BLOQUE'))
);

CREATE TABLE onboarding_documents (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    file_id UUID NOT NULL REFERENCES onboarding_files(id),
    kind TEXT NOT NULL DEFAULT 'document',
    step_key TEXT,
    title TEXT NOT NULL,
    file_name TEXT NOT NULL,
    mime_type TEXT NOT NULL DEFAULT 'application/pdf',
    size_bytes INTEGER NOT NULL,
    sha256 TEXT NOT NULL,
    content BYTEA NOT NULL,
    uploaded_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CONSTRAINT onboarding_documents_kind_check
        CHECK (kind IN ('document', 'to_countersign', 'countersigned'))
);
CREATE INDEX onboarding_documents_file_idx ON onboarding_documents (file_id, created_at);

-- Actions awaiting the CEO. A counter-signature ordered by the CEO stays
-- EN_COURS until an agent returns the signed PDF.
CREATE TABLE onboarding_ceo_requests (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    file_id UUID NOT NULL REFERENCES onboarding_files(id),
    request_type TEXT NOT NULL,
    step_key TEXT,
    reason TEXT,
    status TEXT NOT NULL DEFAULT 'EN_ATTENTE',
    document_id UUID REFERENCES onboarding_documents(id),
    signed_document_id UUID REFERENCES onboarding_documents(id),
    requested_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    ordered_by TEXT,
    ordered_at TIMESTAMPTZ,
    resolved_by TEXT,
    resolved_at TIMESTAMPTZ,
    CONSTRAINT onboarding_ceo_requests_type_check
        CHECK (request_type IN ('FEU_VERT', 'CONTRE_SIGNATURE', 'RAPPROCHEMENT', 'ACTIVATION')),
    CONSTRAINT onboarding_ceo_requests_status_check
        CHECK (status IN ('EN_ATTENTE', 'EN_COURS', 'FAIT', 'ANNULE'))
);
CREATE INDEX onboarding_ceo_requests_file_idx ON onboarding_ceo_requests (file_id, status);

-- Journal: append-only, a correction is a new dated entry.
CREATE TABLE onboarding_events (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    file_id UUID NOT NULL REFERENCES onboarding_files(id),
    event_type TEXT NOT NULL,
    step_key TEXT,
    actor TEXT NOT NULL,
    note TEXT,
    metadata JSONB,
    document_id UUID REFERENCES onboarding_documents(id),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX onboarding_events_file_idx ON onboarding_events (file_id, created_at);

CREATE FUNCTION onboarding_guard_events() RETURNS trigger LANGUAGE plpgsql AS $fn$
BEGIN
    RAISE EXCEPTION 'The onboarding journal is append-only; record a correcting entry instead';
END;
$fn$;
CREATE TRIGGER trg_onboarding_events_guard BEFORE UPDATE OR DELETE ON onboarding_events
    FOR EACH ROW EXECUTE FUNCTION onboarding_guard_events();

CREATE TRIGGER trg_onboarding_files_updated BEFORE UPDATE ON onboarding_files
    FOR EACH ROW EXECUTE FUNCTION update_updated_at_column();

ALTER TABLE onboarding_files ENABLE ROW LEVEL SECURITY;
ALTER TABLE onboarding_steps ENABLE ROW LEVEL SECURITY;
ALTER TABLE onboarding_documents ENABLE ROW LEVEL SECURITY;
ALTER TABLE onboarding_ceo_requests ENABLE ROW LEVEL SECURITY;
ALTER TABLE onboarding_events ENABLE ROW LEVEL SECURITY;
CREATE POLICY onboarding_files_admin ON onboarding_files FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY onboarding_steps_admin ON onboarding_steps FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY onboarding_documents_admin ON onboarding_documents FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY onboarding_ceo_requests_admin ON onboarding_ceo_requests FOR ALL
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role))
    WITH CHECK (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
CREATE POLICY onboarding_events_admin ON onboarding_events FOR SELECT
    USING (has_role(auth.uid(), 'admin'::app_role) OR has_role(auth.uid(), 'superadmin'::app_role));
END
$onb$;