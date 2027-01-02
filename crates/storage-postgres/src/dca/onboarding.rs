//! Shareholder onboarding (DFC-ORUS-007): one file per investor, the steps of
//! their journey, the actions awaiting the CEO, the documents and an
//! append-only journal. The IRO agent writes the progress; the CEO acts
//! (counter-signature order, qualification sign-off, activation) are gated by
//! the API, which also creates the investor's sign-in.

use base64::{engine::general_purpose::STANDARD, Engine};
use diesel::PgConnection;
use serde::Deserialize;
use serde_json::{json, Value};
use wealthfolio_core::Result;

use super::portal::decode_document;
use super::{
    actor, enum_arg, execute, fetch, fetch_as, fetch_required, invalid, load_shareholder,
    required_str, str_arg, transaction, DcaRepository, NAME_SQL,
};

pub const REGIMES: [&str; 2] = ["DCA", "HORS_DCA"];
pub const STEP_STATUSES: [&str; 5] = ["A_FAIRE", "EN_COURS", "FAIT", "EN_ATTENTE_CEO", "BLOQUE"];
pub const QUALIFICATIONS: [&str; 3] = ["QUALIFIE", "NON_QUALIFIE", "NON_RENSEIGNE"];
pub const CEO_REQUEST_TYPES: [&str; 4] = [
    "FEU_VERT",
    "CONTRE_SIGNATURE",
    "RAPPROCHEMENT",
    "ACTIVATION",
];
pub const REQUEST_STATUSES: [&str; 4] = ["EN_ATTENTE", "EN_COURS", "FAIT", "ANNULE"];
const FILE_STATUSES: [&str; 2] = ["EN_COURS", "ACTIF"];
const DOCUMENT_KINDS: [&str; 2] = ["document", "to_countersign"];

pub const DCA_STEPS: [&str; 8] = [
    "pre_souscription",
    "documentation_legale",
    "coordonnees_versement",
    "premier_versement",
    "reporting",
    "support",
    "rappels_conversion",
    "lock_up",
];
pub const HORS_DCA_STEPS: [&str; 7] = [
    "pre_souscription",
    "documentation_legale",
    "calcul_versement",
    "reception_activation",
    "reporting_trimestriel",
    "support",
    "lock_up",
];

fn steps_of(regime: &str) -> &'static [&'static str] {
    if regime == "DCA" {
        &DCA_STEPS
    } else {
        &HORS_DCA_STEPS
    }
}

/// The step closed by the reconciliation of the investor's payment.
fn payment_step(regime: &str) -> &'static str {
    if regime == "DCA" {
        "premier_versement"
    } else {
        "calcul_versement"
    }
}

fn check_step<'a>(regime: &str, step: &'a str) -> Result<&'a str> {
    if steps_of(regime).contains(&step) {
        Ok(step)
    } else {
        Err(invalid(format!(
            "step must be one of ({regime}): {}",
            steps_of(regime).join(", ")
        )))
    }
}

/// Summary of a file. Expects `f` (onboarding_files), `p` (profiles) and `c`
/// (shareholder_compliance_info) in scope.
const FILE_JSON: &str = "jsonb_build_object('id', f.id, 'userId', f.user_id, 'name', {NAME}, 'email', p.email,
    'regime', f.regime, 'status', f.status, 'currentStep', f.current_step,
    'currentStepStatus', (SELECT s.status FROM onboarding_steps s WHERE s.file_id = f.id AND s.step_key = f.current_step),
    'qualification', f.qualification, 'portalAccess', f.portal_access, 'houseOfCompanies', f.house_of_companies,
    'activatedAt', f.activated_at, 'activatedBy', f.activated_by, 'createdBy', f.created_by,
    'createdAt', f.created_at, 'updatedAt', f.updated_at, 'ageDays', current_date - f.created_at::date,
    'stepsDone', (SELECT count(*) FROM onboarding_steps s WHERE s.file_id = f.id AND s.status = 'FAIT'),
    'stepsTotal', (SELECT count(*) FROM onboarding_steps s WHERE s.file_id = f.id),
    'pendingCeo', (SELECT count(*) FROM onboarding_ceo_requests r WHERE r.file_id = f.id AND r.status = 'EN_ATTENTE'),
    'nextAction', COALESCE(
        (SELECT jsonb_build_object('actor', 'CEO', 'type', r.request_type, 'step', r.step_key, 'reason', r.reason)
         FROM onboarding_ceo_requests r WHERE r.file_id = f.id AND r.status = 'EN_ATTENTE' ORDER BY r.created_at LIMIT 1),
        (SELECT jsonb_build_object('actor', 'AGENT', 'type', r.request_type, 'step', r.step_key,
                'reason', 'Contre-signature ordonnée : un agent doit la faire dans Hangar et renvoyer le PDF signé')
         FROM onboarding_ceo_requests r WHERE r.file_id = f.id AND r.status = 'EN_COURS' ORDER BY r.created_at LIMIT 1),
        CASE WHEN f.house_of_companies = 'A_FAIRE' THEN jsonb_build_object('actor', 'CEO',
            'type', 'HOUSE_OF_COMPANIES', 'step', NULL, 'reason', 'Formalités House of Companies à faire') END,
        CASE WHEN f.current_step IS NOT NULL THEN jsonb_build_object('actor', 'IRO', 'type', 'ETAPE',
            'step', f.current_step, 'reason', NULL) END))";

const FILE_FROM: &str = "FROM onboarding_files f
    JOIN profiles p ON p.id = f.user_id
    LEFT JOIN shareholder_compliance_info c ON c.user_id = f.user_id";

/// Columns of a document, without its content.
const DOCUMENT_JSON: &str = "jsonb_build_object('id', d.id, 'fileId', d.file_id, 'kind', d.kind,
    'step', d.step_key, 'title', d.title, 'fileName', d.file_name, 'mimeType', d.mime_type,
    'sizeBytes', d.size_bytes, 'sha256', d.sha256, 'uploadedBy', d.uploaded_by, 'createdAt', d.created_at)";

const REQUEST_JSON: &str = "jsonb_build_object('id', r.id, 'fileId', r.file_id, 'type', r.request_type,
    'step', r.step_key, 'reason', r.reason, 'status', r.status, 'documentId', r.document_id,
    'signedDocumentId', r.signed_document_id, 'requestedBy', r.requested_by, 'createdAt', r.created_at,
    'orderedBy', r.ordered_by, 'orderedAt', r.ordered_at, 'resolvedBy', r.resolved_by, 'resolvedAt', r.resolved_at)";

fn file_json() -> String {
    FILE_JSON.replace("{NAME}", NAME_SQL)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FileRow {
    id: String,
    user_id: String,
    regime: String,
    status: String,
    qualification: String,
}

/// The file named by `fileId`, or else the file of `userId`.
fn load_file(conn: &mut PgConnection, args: &Value) -> Result<FileRow> {
    let file_id = str_arg(args, "fileId");
    let user_id = str_arg(args, "userId");
    if file_id.is_none() && user_id.is_none() {
        return Err(invalid("Missing fileId (or userId)"));
    }
    fetch_as::<Option<FileRow>>(
        conn,
        "SELECT jsonb_build_object('id', id, 'userId', user_id, 'regime', regime, 'status', status,
                'qualification', qualification) AS result
         FROM onboarding_files
         WHERE id::text = $1->>'fileId' OR ($1->>'fileId' IS NULL AND user_id::text = $1->>'userId')",
        &json!({ "fileId": file_id, "userId": user_id }),
    )?
    .ok_or_else(|| invalid("No onboarding file found"))
}

fn log_event(conn: &mut PgConnection, event: &Value) -> Result<()> {
    execute(
        conn,
        "INSERT INTO onboarding_events (file_id, event_type, step_key, actor, note, metadata, document_id)
         VALUES (($1->>'fileId')::uuid, $1->>'type', $1->>'step', $1->>'actor', $1->>'note',
             NULLIF($1->'metadata', 'null'::jsonb), ($1->>'documentId')::uuid)",
        event,
    )?;
    Ok(())
}

/// Sets the status of a step and returns its previous status.
fn set_step(
    conn: &mut PgConnection,
    file_id: &str,
    step: &str,
    status: &str,
    actor: &str,
    note: Option<&str>,
) -> Result<String> {
    let params =
        json!({ "fileId": file_id, "step": step, "status": status, "actor": actor, "note": note });
    let previous: Option<String> = fetch_as(
        conn,
        "SELECT to_jsonb(status) AS result FROM onboarding_steps
         WHERE file_id::text = $1->>'fileId' AND step_key = $1->>'step'",
        &params,
    )?;
    let previous = previous.ok_or_else(|| invalid(format!("No step {step} in this file")))?;
    execute(
        conn,
        "UPDATE onboarding_steps SET status = $1->>'status', actor = $1->>'actor',
             note = COALESCE($1->>'note', note), updated_at = now()
         WHERE file_id::text = $1->>'fileId' AND step_key = $1->>'step'",
        &params,
    )?;
    Ok(previous)
}

/// The current step is the first one not yet done.
fn advance(conn: &mut PgConnection, file_id: &str) -> Result<()> {
    execute(
        conn,
        "UPDATE onboarding_files f SET current_step = (SELECT s.step_key FROM onboarding_steps s
             WHERE s.file_id = f.id AND s.status <> 'FAIT' ORDER BY s.position LIMIT 1)
         WHERE f.id::text = $1->>'fileId'",
        &json!({ "fileId": file_id }),
    )?;
    Ok(())
}

/// Opens a request to the CEO, or refreshes the one already waiting for the same act.
fn open_request(conn: &mut PgConnection, request: &Value) -> Result<Value> {
    fetch_required(
        conn,
        "WITH existing AS (
            UPDATE onboarding_ceo_requests SET reason = COALESCE($1->>'reason', reason),
                document_id = COALESCE(($1->>'documentId')::uuid, document_id)
            WHERE file_id::text = $1->>'fileId' AND request_type = $1->>'type' AND status = 'EN_ATTENTE'
              AND step_key IS NOT DISTINCT FROM $1->>'step'
            RETURNING *),
         inserted AS (
            INSERT INTO onboarding_ceo_requests (file_id, request_type, step_key, reason, document_id, requested_by)
            SELECT ($1->>'fileId')::uuid, $1->>'type', $1->>'step', $1->>'reason', ($1->>'documentId')::uuid,
                $1->>'actor'
            WHERE NOT EXISTS (SELECT 1 FROM existing)
            RETURNING *)
         SELECT to_jsonb(r) AS result FROM (SELECT * FROM existing UNION ALL SELECT * FROM inserted) r LIMIT 1",
        request,
        "The request to the CEO could not be recorded",
    )
}

/// Closes the open requests of a type; returns how many were closed.
fn resolve_requests(
    conn: &mut PgConnection,
    file_id: &str,
    request_type: &str,
    actor: &str,
) -> Result<usize> {
    execute(
        conn,
        "UPDATE onboarding_ceo_requests SET status = 'FAIT', resolved_by = $1->>'actor', resolved_at = now()
         WHERE file_id::text = $1->>'fileId' AND request_type = $1->>'type'
           AND status IN ('EN_ATTENTE', 'EN_COURS')",
        &json!({ "fileId": file_id, "type": request_type, "actor": actor }),
    )
}

fn require_document(conn: &mut PgConnection, file_id: &str, document_id: &str) -> Result<()> {
    let found: Option<bool> = fetch_as(
        conn,
        "SELECT to_jsonb(true) AS result FROM onboarding_documents
         WHERE id::text = $1->>'id' AND file_id::text = $1->>'fileId'",
        &json!({ "id": document_id, "fileId": file_id }),
    )?;
    found
        .map(|_| ())
        .ok_or_else(|| invalid(format!("No document {document_id} in this file")))
}

fn store_document(conn: &mut PgConnection, document: &Value) -> Result<Value> {
    fetch_required(
        conn,
        &format!(
            "WITH d AS (
                INSERT INTO onboarding_documents (file_id, kind, step_key, title, file_name, mime_type,
                    size_bytes, sha256, content, uploaded_by)
                SELECT ($1->>'fileId')::uuid, $1->>'kind', $1->>'step', $1->>'title', $1->>'fileName',
                    $1->>'mimeType', length(b.content), encode(sha256(b.content), 'hex'), b.content, $1->>'actor'
                FROM (SELECT decode($1->>'content', 'base64') AS content) b
                RETURNING *)
             SELECT {DOCUMENT_JSON} AS result FROM d"
        ),
        document,
        "The document could not be stored",
    )
}

fn ensure_open(file: &FileRow) -> Result<()> {
    if file.status == "ACTIF" {
        Err(invalid("This file is already active"))
    } else {
        Ok(())
    }
}

impl DcaRepository {
    // ----- Reads -------------------------------------------------------------

    pub fn list_onboarding_files(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT COALESCE(jsonb_agg({} ORDER BY f.created_at DESC), '[]') AS result {FILE_FROM}
             WHERE (($1->>'status') IS NULL OR f.status = $1->>'status')
               AND (($1->>'regime') IS NULL OR f.regime = $1->>'regime')",
            file_json()
        );
        Ok(fetch(
            &mut conn,
            &sql,
            &json!({
                "status": enum_arg(args, "status", &FILE_STATUSES)?,
                "regime": enum_arg(args, "regime", &REGIMES)?,
            }),
        )?
        .unwrap_or(json!([])))
    }

    /// The whole file: steps, requests to the CEO, documents (without their
    /// content), journal, the investor's payments and the unmatched payments.
    pub fn get_onboarding_file(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let file = load_file(&mut conn, args)?;
        self.file_detail(&mut conn, &file.id)
    }

    fn file_detail(&self, conn: &mut PgConnection, file_id: &str) -> Result<Value> {
        let payment = "jsonb_build_object('id', k.id, 'userId', k.user_id, 'period', k.period,
            'valueDate', k.value_date, 'amount', k.received_amount, 'expectedAmount', k.expected_amount,
            'currency', k.currency, 'amountGbp', k.amount_gbp, 'status', k.status,
            'bankReference', k.bank_reference, 'notes', k.notes)";
        let sql = format!(
            "SELECT jsonb_build_object(
                'file', (SELECT {file} {FILE_FROM} WHERE f.id::text = $1->>'id'),
                'steps', (SELECT COALESCE(jsonb_agg(jsonb_build_object('step', s.step_key, 'position', s.position,
                        'status', s.status, 'actor', s.actor, 'note', s.note, 'updatedAt', s.updated_at)
                        ORDER BY s.position), '[]')
                    FROM onboarding_steps s WHERE s.file_id::text = $1->>'id'),
                'requests', (SELECT COALESCE(jsonb_agg({REQUEST_JSON} ORDER BY r.created_at DESC), '[]')
                    FROM onboarding_ceo_requests r WHERE r.file_id::text = $1->>'id'),
                'documents', (SELECT COALESCE(jsonb_agg({DOCUMENT_JSON} ORDER BY d.created_at DESC), '[]')
                    FROM onboarding_documents d WHERE d.file_id::text = $1->>'id'),
                'events', (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', e.id, 'type', e.event_type,
                        'step', e.step_key, 'actor', e.actor, 'note', e.note, 'metadata', e.metadata,
                        'documentId', e.document_id, 'createdAt', e.created_at) ORDER BY e.created_at DESC), '[]')
                    FROM onboarding_events e WHERE e.file_id::text = $1->>'id'),
                'payments', (SELECT COALESCE(jsonb_agg({payment} ORDER BY k.value_date DESC NULLS LAST), '[]')
                    FROM dca_contributions k
                    WHERE k.user_id = (SELECT user_id FROM onboarding_files WHERE id::text = $1->>'id')),
                'unmatchedPayments', (SELECT COALESCE(jsonb_agg({payment} ORDER BY k.value_date DESC NULLS LAST), '[]')
                    FROM dca_contributions k
                    WHERE k.user_id IS NULL AND k.status IN ('unmatched', 'cashed'))
             ) AS result",
            file = file_json(),
        );
        Ok(fetch(conn, &sql, &json!({ "id": file_id }))?.unwrap_or(Value::Null))
    }

    /// A document of a file with its content in base64, e.g. for an agent to
    /// counter-sign it in Hangar.
    pub fn get_onboarding_document(&self, args: &Value) -> Result<Value> {
        let id = required_str(args, "documentId")?;
        let mut conn = self.conn()?;
        fetch_required(
            &mut conn,
            &format!(
                "SELECT {DOCUMENT_JSON} || jsonb_build_object('contentBase64', translate(encode(d.content, 'base64'), E'\\n', ''))
                     AS result
                 FROM onboarding_documents d WHERE d.id::text = $1->>'id'"
            ),
            &json!({ "id": id }),
            &format!("No onboarding document {id}"),
        )
    }

    /// Requests to the CEO across files; by default the counter-signatures the
    /// CEO ordered, waiting for an agent.
    pub fn list_onboarding_requests(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT COALESCE(jsonb_agg({REQUEST_JSON} || jsonb_build_object('name', {NAME_SQL}, 'regime', f.regime,
                    'document', (SELECT {DOCUMENT_JSON} FROM onboarding_documents d WHERE d.id = r.document_id))
                ORDER BY r.created_at), '[]') AS result
             FROM onboarding_ceo_requests r
             JOIN onboarding_files f ON f.id = r.file_id
             JOIN profiles p ON p.id = f.user_id
             LEFT JOIN shareholder_compliance_info c ON c.user_id = f.user_id
             WHERE r.status = $1->>'status' AND (($1->>'type') IS NULL OR r.request_type = $1->>'type')"
        );
        Ok(fetch(
            &mut conn,
            &sql,
            &json!({
                "status": enum_arg(args, "status", &REQUEST_STATUSES)?.unwrap_or("EN_COURS"),
                "type": enum_arg(args, "type", &CEO_REQUEST_TYPES)?,
            }),
        )?
        .unwrap_or(json!([])))
    }

    /// Whether the investor portal stays closed to this user: their onboarding
    /// file exists and is not activated yet.
    pub fn onboarding_portal_closed(&self, user_id: &str) -> Result<bool> {
        let mut conn = self.conn()?;
        Ok(fetch_as::<Option<bool>>(
            &mut conn,
            "SELECT to_jsonb(NOT portal_access) AS result FROM onboarding_files WHERE user_id::text = $1->>'userId'",
            &json!({ "userId": user_id }),
        )?
        .unwrap_or(false))
    }

    /// The Orus user signed up with this email, if any.
    pub fn find_user_by_email(&self, email: &str) -> Result<Option<String>> {
        let mut conn = self.conn()?;
        fetch_as(
            &mut conn,
            "SELECT to_jsonb(id::text) AS result FROM profiles WHERE lower(email) = lower($1->>'email') LIMIT 1",
            &json!({ "email": email }),
        )
    }

    // ----- IRO (and CEO) writes ---------------------------------------------------

    /// Opens the file of an Orus user (the API creates the user first when only
    /// an email is given), with every step of their journey to do.
    pub fn create_onboarding_file(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let user_id = required_str(args, "userId")?;
        let regime =
            enum_arg(args, "regime", &REGIMES)?.ok_or_else(|| invalid("Missing regime"))?;
        let qualification =
            enum_arg(args, "qualification", &QUALIFICATIONS)?.unwrap_or("NON_RENSEIGNE");
        let actor = actor(args, default_actor);
        let mut conn = self.conn()?;
        let file_id = transaction(&mut conn, |conn| {
            load_shareholder(conn, user_id)?;
            let file_id: Option<String> = fetch_as(
                conn,
                "INSERT INTO onboarding_files (user_id, regime, qualification, current_step, created_by)
                 VALUES (($1->>'userId')::uuid, $1->>'regime', $1->>'qualification', $1->>'step', $1->>'actor')
                 ON CONFLICT (user_id) DO NOTHING
                 RETURNING to_jsonb(id) AS result",
                &json!({ "userId": user_id, "regime": regime, "qualification": qualification,
                         "step": steps_of(regime)[0], "actor": actor }),
            )?;
            let file_id = file_id
                .ok_or_else(|| invalid("This shareholder already has an onboarding file"))?;
            for (position, step) in steps_of(regime).iter().enumerate() {
                execute(
                    conn,
                    "INSERT INTO onboarding_steps (file_id, step_key, position)
                     VALUES (($1->>'fileId')::uuid, $1->>'step', ($1->>'position')::int)",
                    &json!({ "fileId": file_id, "step": step, "position": position + 1 }),
                )?;
            }
            // Investors sign in to the portal with the viewer role once activated.
            execute(
                conn,
                "INSERT INTO user_roles (user_id, role)
                 SELECT ($1->>'userId')::uuid, 'viewer'::app_role
                 WHERE NOT EXISTS (SELECT 1 FROM user_roles WHERE user_id::text = $1->>'userId')",
                &json!({ "userId": user_id }),
            )?;
            log_event(
                conn,
                &json!({ "fileId": file_id, "type": "creation", "actor": actor,
                         "note": str_arg(args, "note"),
                         "metadata": { "regime": regime, "qualification": qualification } }),
            )?;
            if qualification == "NON_QUALIFIE" {
                open_request(
                    conn,
                    &json!({ "fileId": file_id, "type": "FEU_VERT", "actor": actor,
                             "reason": str_arg(args, "note").unwrap_or("Qualification non acquise") }),
                )?;
            }
            Ok(file_id)
        })?;
        self.file_detail(&mut conn, &file_id)
    }

    /// Records the progress of a step. EN_ATTENTE_CEO opens a request to the
    /// CEO; FAIT moves the current step to the next one not done.
    pub fn update_onboarding_step(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let status =
            enum_arg(args, "status", &STEP_STATUSES)?.ok_or_else(|| invalid("Missing status"))?;
        let note = str_arg(args, "note");
        let ceo_action = enum_arg(args, "ceoAction", &CEO_REQUEST_TYPES)?;
        let document_id = str_arg(args, "documentId");
        let actor = actor(args, default_actor);
        let mut conn = self.conn()?;
        let file = load_file(&mut conn, args)?;
        let step = check_step(&file.regime, required_str(args, "step")?)?;
        if status == "EN_ATTENTE_CEO" && (ceo_action.is_none() || note.is_none()) {
            return Err(invalid(
                "EN_ATTENTE_CEO needs the ceoAction awaited and a note giving its reason",
            ));
        }
        if status == "FAIT" && step == "reception_activation" && file.status != "ACTIF" {
            return Err(invalid(
                "reception_activation is done by the CEO's activation (activate_onboarding)",
            ));
        }
        transaction(&mut conn, |conn| {
            if status == "FAIT" {
                let open_signature: Option<bool> = fetch_as(
                    conn,
                    "SELECT to_jsonb(true) AS result FROM onboarding_ceo_requests
                     WHERE file_id::text = $1->>'fileId' AND step_key = $1->>'step'
                       AND request_type = 'CONTRE_SIGNATURE' AND status IN ('EN_ATTENTE', 'EN_COURS') LIMIT 1",
                    &json!({ "fileId": file.id, "step": step }),
                )?;
                if open_signature.is_some() {
                    return Err(invalid(
                        "A counter-signature is open on this step: it is done when the signed PDF is returned \
                         (complete_countersignature)",
                    ));
                }
            }
            if let Some(document_id) = document_id {
                require_document(conn, &file.id, document_id)?;
            }
            let previous = set_step(conn, &file.id, step, status, &actor, note)?;
            if let (true, Some(action)) = (status == "EN_ATTENTE_CEO", ceo_action) {
                open_request(
                    conn,
                    &json!({ "fileId": file.id, "type": action, "step": step, "reason": note,
                             "documentId": document_id, "actor": actor }),
                )?;
            }
            advance(conn, &file.id)?;
            log_event(
                conn,
                &json!({ "fileId": file.id, "type": "etape", "step": step, "actor": actor, "note": note,
                         "documentId": document_id,
                         "metadata": { "from": previous, "to": status, "ceoAction": ceo_action } }),
            )
        })?;
        self.file_detail(&mut conn, &file.id)
    }

    /// Journals a send, a contact or any fact of the file.
    pub fn log_onboarding_event(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let note = required_str(args, "note")?;
        let mut conn = self.conn()?;
        let file = load_file(&mut conn, args)?;
        let step = str_arg(args, "step")
            .map(|s| check_step(&file.regime, s))
            .transpose()?;
        if let Some(document_id) = str_arg(args, "documentId") {
            require_document(&mut conn, &file.id, document_id)?;
        }
        log_event(
            &mut conn,
            &json!({ "fileId": file.id, "type": str_arg(args, "eventType").unwrap_or("note"),
                     "step": step, "actor": actor(args, default_actor), "note": note,
                     "documentId": str_arg(args, "documentId"),
                     "metadata": args.get("metadata").cloned().unwrap_or(Value::Null) }),
        )?;
        self.file_detail(&mut conn, &file.id)
    }

    /// Records the qualification. NON_QUALIFIE asks the CEO for a green light;
    /// only the CEO lifts it (approve_onboarding_qualification).
    pub fn set_onboarding_qualification(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let qualification = enum_arg(args, "qualification", &QUALIFICATIONS)?
            .ok_or_else(|| invalid("Missing qualification"))?;
        let note = str_arg(args, "note");
        let actor = actor(args, default_actor);
        let mut conn = self.conn()?;
        let file = load_file(&mut conn, args)?;
        if file.qualification == "NON_QUALIFIE" && qualification != "NON_QUALIFIE" {
            return Err(invalid(
                "The file is NON_QUALIFIE: only the CEO's green light lifts it (approve_onboarding_qualification)",
            ));
        }
        transaction(&mut conn, |conn| {
            execute(
                conn,
                "UPDATE onboarding_files SET qualification = $1->>'q' WHERE id::text = $1->>'fileId'",
                &json!({ "fileId": file.id, "q": qualification }),
            )?;
            if qualification == "NON_QUALIFIE" {
                open_request(
                    conn,
                    &json!({ "fileId": file.id, "type": "FEU_VERT", "actor": actor,
                             "reason": note.unwrap_or("Qualification non acquise") }),
                )?;
            }
            log_event(
                conn,
                &json!({ "fileId": file.id, "type": "qualification", "actor": actor, "note": note,
                         "metadata": { "from": file.qualification, "to": qualification } }),
            )
        })?;
        self.file_detail(&mut conn, &file.id)
    }

    /// Attaches a document; `to_countersign` marks one the CEO will counter-sign.
    pub fn add_onboarding_document(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let file_name = required_str(args, "fileName")?;
        let mime_type = str_arg(args, "mimeType").unwrap_or("application/pdf");
        let content = decode_document(required_str(args, "contentBase64")?, mime_type)?;
        let kind = enum_arg(args, "kind", &DOCUMENT_KINDS)?.unwrap_or("document");
        let actor = actor(args, default_actor);
        let mut conn = self.conn()?;
        let file = load_file(&mut conn, args)?;
        let step = str_arg(args, "step")
            .map(|s| check_step(&file.regime, s))
            .transpose()?;
        let document = transaction(&mut conn, |conn| {
            let document = store_document(
                conn,
                &json!({ "fileId": file.id, "kind": kind, "step": step,
                         "title": str_arg(args, "title").unwrap_or(file_name), "fileName": file_name,
                         "mimeType": mime_type, "content": STANDARD.encode(&content), "actor": actor }),
            )?;
            log_event(
                conn,
                &json!({ "fileId": file.id, "type": "document", "step": step, "actor": actor,
                         "note": str_arg(args, "note"), "documentId": document["id"],
                         "metadata": { "kind": kind, "fileName": file_name } }),
            )?;
            Ok(document)
        })?;
        Ok(json!({ "document": document, "file": self.file_detail(&mut conn, &file.id)? }))
    }

    /// Attaches a received payment to the investor: it closes the payment step
    /// and asks the CEO to activate the file.
    pub fn reconcile_onboarding_payment(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let payment_id = required_str(args, "paymentId")?;
        let note = str_arg(args, "note");
        let actor = actor(args, default_actor);
        let file = {
            let mut conn = self.conn()?;
            let file = load_file(&mut conn, args)?;
            let payment: Value = fetch_required(
                &mut conn,
                "SELECT jsonb_build_object('userId', k.user_id, 'status', k.status, 'valueDate', k.value_date,
                        'amount', k.received_amount, 'currency', k.currency,
                        'bankReconciled', k.received_amount > 0 AND k.received_amount =
                            (SELECT COALESCE(sum(e.amount), 0) FROM bank_reconciliation_events e
                             WHERE e.payment_id = k.id AND e.reverses_id IS NULL
                               AND NOT EXISTS (SELECT 1 FROM bank_reconciliation_events r WHERE r.reverses_id = e.id))) AS result
                 FROM dca_contributions k WHERE k.id::text = $1->>'id'",
                &json!({ "id": payment_id }),
                &format!("No payment {payment_id}"),
            )?;
            if !matches!(payment["status"].as_str(), Some("cashed" | "unmatched")) {
                return Err(invalid(
                    "Only a received payment (cashed or unmatched) can be reconciled",
                ));
            }
            if payment["bankReconciled"] != true {
                return Err(invalid("Match the payment to its bank transaction first"));
            }
            if payment["userId"]
                .as_str()
                .is_some_and(|owner| owner != file.user_id)
            {
                return Err(invalid("This payment belongs to another shareholder"));
            }
            file
        };
        let payment = self.update_payment(
            &json!({ "paymentId": payment_id, "userId": file.user_id, "actor": actor }),
            &actor,
        )?;
        let mut conn = self.conn()?;
        let step = payment_step(&file.regime);
        transaction(&mut conn, |conn| {
            set_step(conn, &file.id, step, "FAIT", &actor, note)?;
            resolve_requests(conn, &file.id, "RAPPROCHEMENT", &actor)?;
            if file.status != "ACTIF" {
                open_request(
                    conn,
                    &json!({ "fileId": file.id, "type": "ACTIVATION", "actor": actor,
                             "reason": "Versement rapproché : activation de l'investisseur" }),
                )?;
            }
            advance(conn, &file.id)?;
            log_event(
                conn,
                &json!({ "fileId": file.id, "type": "rapprochement", "step": step, "actor": actor,
                         "note": note, "metadata": { "paymentId": payment_id } }),
            )
        })?;
        Ok(json!({ "payment": payment, "file": self.file_detail(&mut conn, &file.id)? }))
    }

    /// Returns the PDF counter-signed in Hangar for a request the CEO ordered.
    pub fn complete_countersignature(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let request_id = required_str(args, "requestId")?;
        let file_name = required_str(args, "fileName")?;
        let mime_type = str_arg(args, "mimeType").unwrap_or("application/pdf");
        let content = decode_document(required_str(args, "contentBase64")?, mime_type)?;
        let actor = actor(args, default_actor);
        let mut conn = self.conn()?;
        let request: Value = fetch_required(
            &mut conn,
            "SELECT jsonb_build_object('fileId', file_id, 'status', status, 'step', step_key,
                    'type', request_type) AS result
             FROM onboarding_ceo_requests WHERE id::text = $1->>'id'",
            &json!({ "id": request_id }),
            &format!("No request {request_id}"),
        )?;
        if request["type"] != "CONTRE_SIGNATURE" || request["status"] != "EN_COURS" {
            return Err(invalid(
                "Only a counter-signature ordered by the CEO (status EN_COURS) can be completed",
            ));
        }
        let file_id = request["fileId"].as_str().unwrap_or_default().to_string();
        let step = request["step"].as_str().map(str::to_string);
        transaction(&mut conn, |conn| {
            let document = store_document(
                conn,
                &json!({ "fileId": file_id, "kind": "countersigned", "step": step,
                         "title": str_arg(args, "title").unwrap_or(file_name), "fileName": file_name,
                         "mimeType": mime_type, "content": STANDARD.encode(&content), "actor": actor }),
            )?;
            execute(
                conn,
                "UPDATE onboarding_ceo_requests SET status = 'FAIT', signed_document_id = ($1->>'documentId')::uuid,
                     resolved_by = $1->>'actor', resolved_at = now()
                 WHERE id::text = $1->>'id'",
                &json!({ "id": request_id, "documentId": document["id"], "actor": actor }),
            )?;
            if let Some(step) = step.as_deref() {
                set_step(conn, &file_id, step, "FAIT", &actor, Some("Contre-signé"))?;
                advance(conn, &file_id)?;
            }
            log_event(
                conn,
                &json!({ "fileId": file_id, "type": "contre_signature_recue", "step": step, "actor": actor,
                         "note": str_arg(args, "note"), "documentId": document["id"],
                         "metadata": { "requestId": request_id } }),
            )
        })?;
        self.file_detail(&mut conn, &file_id)
    }

    pub fn mark_house_of_companies_done(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let actor = actor(args, default_actor);
        let mut conn = self.conn()?;
        let file = load_file(&mut conn, args)?;
        if file.status != "ACTIF" {
            return Err(invalid(
                "House of Companies follows the activation of the file",
            ));
        }
        transaction(&mut conn, |conn| {
            execute(
                conn,
                "UPDATE onboarding_files SET house_of_companies = 'FAIT' WHERE id::text = $1->>'fileId'",
                &json!({ "fileId": file.id }),
            )?;
            log_event(
                conn,
                &json!({ "fileId": file.id, "type": "house_of_companies", "actor": actor,
                         "note": str_arg(args, "note") }),
            )
        })?;
        self.file_detail(&mut conn, &file.id)
    }

    // ----- CEO acts (gated by the API) ---------------------------------------------

    /// Green light: lifts a NON_QUALIFIE.
    pub fn approve_onboarding_qualification(
        &self,
        args: &Value,
        default_actor: &str,
    ) -> Result<Value> {
        let actor = actor(args, default_actor);
        let mut conn = self.conn()?;
        let file = load_file(&mut conn, args)?;
        transaction(&mut conn, |conn| {
            execute(
                conn,
                "UPDATE onboarding_files SET qualification = 'QUALIFIE' WHERE id::text = $1->>'fileId'",
                &json!({ "fileId": file.id }),
            )?;
            resolve_requests(conn, &file.id, "FEU_VERT", &actor)?;
            log_event(
                conn,
                &json!({ "fileId": file.id, "type": "feu_vert", "actor": actor, "note": str_arg(args, "note"),
                         "metadata": { "from": file.qualification, "to": "QUALIFIE" } }),
            )
        })?;
        self.file_detail(&mut conn, &file.id)
    }

    /// Orders the counter-signature of a document: the request waits for an
    /// agent to sign it in Hangar and return the signed PDF.
    pub fn request_countersignature(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let document_id = required_str(args, "documentId")?;
        let actor = actor(args, default_actor);
        let mut conn = self.conn()?;
        let file = load_file(&mut conn, args)?;
        let step = check_step(
            &file.regime,
            str_arg(args, "step").unwrap_or("documentation_legale"),
        )?;
        transaction(&mut conn, |conn| {
            require_document(conn, &file.id, document_id)?;
            let params = json!({ "fileId": file.id, "step": step, "documentId": document_id,
                                 "actor": actor, "reason": str_arg(args, "note") });
            let updated = execute(
                conn,
                "UPDATE onboarding_ceo_requests SET status = 'EN_COURS', document_id = ($1->>'documentId')::uuid,
                     ordered_by = $1->>'actor', ordered_at = now(), reason = COALESCE($1->>'reason', reason)
                 WHERE id = (SELECT id FROM onboarding_ceo_requests WHERE file_id::text = $1->>'fileId'
                     AND request_type = 'CONTRE_SIGNATURE' AND status = 'EN_ATTENTE'
                     AND step_key IS NOT DISTINCT FROM $1->>'step' ORDER BY created_at LIMIT 1)",
                &params,
            )?;
            if updated == 0 {
                execute(
                    conn,
                    "INSERT INTO onboarding_ceo_requests (file_id, request_type, step_key, reason, status,
                         document_id, requested_by, ordered_by, ordered_at)
                     VALUES (($1->>'fileId')::uuid, 'CONTRE_SIGNATURE', $1->>'step', $1->>'reason', 'EN_COURS',
                         ($1->>'documentId')::uuid, $1->>'actor', $1->>'actor', now())",
                    &params,
                )?;
            }
            set_step(conn, &file.id, step, "EN_COURS", &actor, None)?;
            log_event(
                conn,
                &json!({ "fileId": file.id, "type": "contre_signature_demandee", "step": step, "actor": actor,
                         "note": str_arg(args, "note"), "documentId": document_id }),
            )
        })?;
        self.file_detail(&mut conn, &file.id)
    }

    /// Activation: the investor becomes a shareholder of the fund. Their units
    /// are issued at the next monthly closing from their reconciled payment;
    /// the API then opens their portal access. House of Companies is left to do.
    pub fn activate_onboarding(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let actor = actor(args, default_actor);
        let file = {
            let mut conn = self.conn()?;
            let file = load_file(&mut conn, args)?;
            ensure_open(&file)?;
            if file.qualification == "NON_QUALIFIE" {
                return Err(invalid(
                    "The file is NON_QUALIFIE: give the green light first",
                ));
            }
            let blockers: Value = fetch_required(
                &mut conn,
                "SELECT jsonb_build_object(
                    'openSignatures', (SELECT count(*) FROM onboarding_ceo_requests
                        WHERE file_id::text = $1->>'fileId' AND request_type = 'CONTRE_SIGNATURE'
                          AND status IN ('EN_ATTENTE', 'EN_COURS')),
                    'cashed', EXISTS (SELECT 1 FROM dca_contributions k
                        WHERE k.user_id::text = $1->>'userId' AND k.status = 'cashed'
                          AND k.received_amount > 0 AND k.received_amount =
                            (SELECT COALESCE(sum(e.amount), 0) FROM bank_reconciliation_events e
                             WHERE e.payment_id = k.id AND e.reverses_id IS NULL
                               AND NOT EXISTS (SELECT 1 FROM bank_reconciliation_events r WHERE r.reverses_id = e.id)))) AS result",
                &json!({ "fileId": file.id, "userId": file.user_id }),
                "The file could not be checked",
            )?;
            if blockers["cashed"] != true {
                return Err(invalid(
                    "No reconciled payment for this investor: reconcile their payment first",
                ));
            }
            if blockers["openSignatures"].as_i64().unwrap_or(0) > 0 {
                return Err(invalid(
                    "A counter-signature is still open: it must be returned signed first",
                ));
            }
            file
        };
        if file.regime == "DCA" {
            // BR-26: an active subscriber holds a valid certification.
            self.upsert_subscriber(
                &json!({ "userId": file.user_id, "subscriberStatus": "active" }),
            )?;
        }
        let mut conn = self.conn()?;
        transaction(&mut conn, |conn| {
            execute(
                conn,
                "UPDATE onboarding_files SET status = 'ACTIF', portal_access = true,
                     house_of_companies = 'A_FAIRE', activated_at = now(), activated_by = $1->>'actor'
                 WHERE id::text = $1->>'fileId'",
                &json!({ "fileId": file.id, "actor": actor }),
            )?;
            if file.regime == "HORS_DCA" {
                set_step(conn, &file.id, "reception_activation", "FAIT", &actor, None)?;
            }
            resolve_requests(conn, &file.id, "ACTIVATION", &actor)?;
            advance(conn, &file.id)?;
            log_event(
                conn,
                &json!({ "fileId": file.id, "type": "activation", "actor": actor, "note": str_arg(args, "note"),
                         "metadata": { "unitIssuance": "next monthly closing",
                                       "houseOfCompanies": "A_FAIRE", "portalAccess": true } }),
            )
        })?;
        self.file_detail(&mut conn, &file.id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn journeys_follow_the_spec() {
        assert_eq!(steps_of("DCA").len(), 8);
        assert_eq!(steps_of("HORS_DCA").len(), 7);
        assert!(steps_of("DCA").contains(&payment_step("DCA")));
        assert!(steps_of("HORS_DCA").contains(&payment_step("HORS_DCA")));
        assert!(check_step("DCA", "reception_activation").is_err());
        assert!(check_step("HORS_DCA", "reception_activation").is_ok());
    }
}
