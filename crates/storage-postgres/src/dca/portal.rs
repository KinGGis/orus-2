//! P3 of the DCA programme (DFC-DCA-002 §3.1): the investor portal. Sign-in
//! and invitations are those of Orus; this module serves each subscriber their
//! own position, the programme documents they may receive, their preferences
//! and support requests, and keeps the portal audit trail.

use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::Utc;
use diesel::PgConnection;
use serde::Deserialize;
use serde_json::{json, Value};
use wealthfolio_core::{Error, Result};

use super::{
    actor, certification_valid, enum_arg, execute, fetch, fetch_as, fetch_required, invalid,
    load_shareholder, period_arg, required_str, str_arg, DcaRepository, NAME_SQL,
};

const DOCUMENT_TYPES: [&str; 3] = ["nav_closing", "statement", "other"];
const LANGUAGES: [&str; 2] = ["fr", "en"];
const FREQUENCIES: [&str; 3] = ["monthly", "quarterly", "none"];
const DELIVERIES: [&str; 2] = ["email", "portal"];
const SUPPORT_SUBJECTS: [&str; 4] = ["payment_not_credited", "portal_access", "general", "other"];
const SUPPORT_STATUSES: [&str; 3] = ["open", "answered", "closed"];
const AUDIT_ACTIONS: [&str; 4] = [
    "view_dashboard",
    "download_document",
    "change_prefs",
    "contact_support",
];
const MAX_DOCUMENT_BYTES: usize = 5 * 1024 * 1024;
const MAX_MESSAGE_CHARS: usize = 5000;

/// Columns of a document, without its content.
const DOCUMENT_JSON: &str = "jsonb_build_object('id', d.id, 'documentType', d.document_type,
    'period', d.period, 'userId', d.user_id, 'title', d.title, 'reference', d.reference,
    'fileName', d.file_name, 'mimeType', d.mime_type, 'sizeBytes', d.size_bytes, 'sha256', d.sha256,
    'published', d.published, 'uploadedBy', d.uploaded_by, 'createdAt', d.created_at)";

/// A programme document served to its reader.
pub struct DcaDocumentFile {
    pub file_name: String,
    pub mime_type: String,
    pub content: Vec<u8>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredDocument {
    user_id: Option<String>,
    file_name: String,
    mime_type: String,
    content: String,
}

fn bool_arg(args: &Value, field: &str) -> Result<Option<bool>> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        _ => Err(invalid(format!("{field} must be true or false"))),
    }
}

fn audit(
    conn: &mut PgConnection,
    user_id: &str,
    action: &str,
    metadata: Value,
    ip: Option<&str>,
) -> Result<()> {
    execute(
        conn,
        "INSERT INTO dca_portal_audit (user_id, action, metadata, ip_address)
         VALUES (($1->>'userId')::uuid, $1->>'action', $1->'metadata', $1->>'ip')",
        &json!({ "userId": user_id, "action": action, "metadata": metadata, "ip": ip }),
    )?;
    Ok(())
}

/// Decodes an uploaded document; PDFs must carry the PDF signature.
pub(super) fn decode_document(content_base64: &str, mime_type: &str) -> Result<Vec<u8>> {
    let payload = content_base64
        .split_once("base64,")
        .map_or(content_base64, |(_, data)| data);
    let bytes = STANDARD
        .decode(payload.trim())
        .map_err(|_| invalid("contentBase64 is not valid base64"))?;
    if bytes.is_empty() {
        return Err(invalid("The document is empty"));
    }
    if bytes.len() > MAX_DOCUMENT_BYTES {
        return Err(invalid("The document exceeds 5 MB"));
    }
    if mime_type == "application/pdf" && !bytes.starts_with(b"%PDF") {
        return Err(invalid("The document is not a PDF"));
    }
    Ok(bytes)
}

impl DcaRepository {
    // ----- Investor (own data only) -------------------------------------------

    /// The investor dashboard (§3.1.2): position, payments, closings, the
    /// documents they may download, the projection at conversion, preferences,
    /// support requests and the FAQ.
    pub fn get_investor_portal(&self, user_id: &str, ip: Option<&str>) -> Result<Value> {
        let mut view = self.get_investor_view(user_id)?;
        let mut conn = self.conn()?;
        let certified = load_shareholder(&mut conn, user_id)
            .map(|s| certification_valid(&s, Utc::now().date_naive()))
            .unwrap_or(false);
        let extra = fetch(
            &mut conn,
            &format!(
                "WITH u AS (SELECT COALESCE(sum(units), 0) AS units FROM dca_unit_ledger
                            WHERE user_id::text = $1->>'userId'),
                      f AS (SELECT results->'projection' AS projection, created_at FROM dca_forecasts
                            ORDER BY created_at DESC LIMIT 1)
                 SELECT jsonb_build_object(
                    'fundSharePct', (SELECT round(u.units / NULLIF(n.units_close, 0) * 100, 4)
                        FROM dca_nav_monthly n WHERE n.status = 'published' ORDER BY n.period DESC LIMIT 1),
                    'fundUnits', (SELECT n.units_close FROM dca_nav_monthly n
                        WHERE n.status = 'published' AND n.units_close IS NOT NULL
                        ORDER BY n.period DESC LIMIT 1),
                    'lockupEnd', (SELECT (conversion_date + make_interval(years => lockup_years))::date
                        FROM dca_program ORDER BY created_at LIMIT 1),
                    'conversionDate', (SELECT conversion_date FROM dca_program ORDER BY created_at LIMIT 1),
                    'projection', (SELECT jsonb_build_object('computedAt', f.created_at,
                            'lastMonth', f.projection->>'lastMonth',
                            'scenarios', COALESCE((SELECT jsonb_agg(jsonb_build_object(
                                    'name', sc->>'name', 'monthlyReturnPct', sc->'monthlyReturnPct',
                                    'priceEnd', sc->'priceEnd',
                                    'value', round(u.units * (sc->>'priceEnd')::numeric, 2)))
                                FROM jsonb_array_elements(f.projection->'scenarios') sc
                                WHERE sc->>'priceEnd' IS NOT NULL), '[]'))
                        FROM f),
                    'documents', (SELECT COALESCE(jsonb_agg({DOCUMENT_JSON}
                            ORDER BY d.period DESC NULLS LAST, d.created_at DESC), '[]')
                        FROM dca_documents d
                        WHERE d.published AND (d.user_id IS NULL OR d.user_id::text = $1->>'userId')),
                    'preferences', COALESCE((SELECT to_jsonb(pr) - 'user_id' FROM dca_investor_preferences pr
                        WHERE pr.user_id::text = $1->>'userId'),
                        jsonb_build_object('language', 'fr', 'notification_frequency', 'monthly',
                            'channel_email', true, 'channel_sms', false, 'document_delivery', 'email')),
                    'email', (SELECT COALESCE(c.email, p.email) FROM profiles p
                        LEFT JOIN shareholder_compliance_info c ON c.user_id = p.id
                        WHERE p.id::text = $1->>'userId'),
                    'supportRequests', (SELECT COALESCE(jsonb_agg(to_jsonb(r) - 'user_id'
                            ORDER BY r.created_at DESC), '[]')
                        FROM dca_support_requests r WHERE r.user_id::text = $1->>'userId'),
                    'faq', (SELECT COALESCE(jsonb_agg(jsonb_build_object('id', q.id,
                            'question', q.question, 'answer', q.answer) ORDER BY q.sort_order, q.created_at), '[]')
                        FROM dca_faq q WHERE q.published)
                 ) AS result
                 FROM u"
            ),
            &json!({ "userId": user_id }),
        )?
        .unwrap_or_else(|| json!({}));
        if let (Some(view), Some(extra)) = (view.as_object_mut(), extra.as_object()) {
            view.extend(extra.clone());
            view.insert("certified".to_string(), json!(certified));
        }
        // One dashboard view per hour is enough for the audit trail.
        execute(
            &mut conn,
            "INSERT INTO dca_portal_audit (user_id, action, ip_address)
             SELECT ($1->>'userId')::uuid, 'view_dashboard', $1->>'ip'
             WHERE NOT EXISTS (SELECT 1 FROM dca_portal_audit
                 WHERE user_id::text = $1->>'userId' AND action = 'view_dashboard'
                   AND created_at > now() - interval '1 hour')",
            &json!({ "userId": user_id, "ip": ip }),
        )?;
        Ok(view)
    }

    /// A programme document for its reader: published, general or theirs, and
    /// only with a valid certification (BR-26, AL-08). The download is audited.
    pub fn get_investor_document(
        &self,
        user_id: &str,
        document_id: &str,
        ip: Option<&str>,
    ) -> Result<DcaDocumentFile> {
        let mut conn = self.conn()?;
        let document: Option<StoredDocument> = fetch_as(
            &mut conn,
            "SELECT jsonb_build_object('userId', user_id, 'fileName', file_name, 'mimeType', mime_type,
                    'content', encode(content, 'base64')) AS result
             FROM dca_documents WHERE id::text = $1->>'id' AND published",
            &json!({ "id": document_id }),
        )?;
        let document = document
            .filter(|d| d.user_id.as_deref().is_none_or(|owner| owner == user_id))
            .ok_or_else(|| invalid("Document not found"))?;
        let shareholder = load_shareholder(&mut conn, user_id)?;
        if !certification_valid(&shareholder, Utc::now().date_naive()) {
            return Err(invalid(
                "AL-08: no valid certification: programme documents cannot be downloaded",
            ));
        }
        let content = STANDARD
            .decode(document.content.replace(['\n', '\r'], ""))
            .map_err(|e| Error::Repository(e.to_string()))?;
        audit(
            &mut conn,
            user_id,
            "download_document",
            json!({ "documentId": document_id, "fileName": document.file_name }),
            ip,
        )?;
        Ok(DcaDocumentFile {
            file_name: document.file_name,
            mime_type: document.mime_type,
            content,
        })
    }

    /// The investor's own preferences (§3.1.3).
    pub fn update_investor_preferences(
        &self,
        user_id: &str,
        args: &Value,
        ip: Option<&str>,
    ) -> Result<Value> {
        let params = json!({
            "userId": user_id,
            "language": enum_arg(args, "language", &LANGUAGES)?,
            "frequency": enum_arg(args, "notificationFrequency", &FREQUENCIES)?,
            "email": bool_arg(args, "channelEmail")?,
            "sms": bool_arg(args, "channelSms")?,
            "delivery": enum_arg(args, "documentDelivery", &DELIVERIES)?,
        });
        let mut conn = self.conn()?;
        let saved = fetch_required(
            &mut conn,
            "INSERT INTO dca_investor_preferences AS pr (user_id, language, notification_frequency,
                 channel_email, channel_sms, document_delivery)
             VALUES (($1->>'userId')::uuid, COALESCE($1->>'language', 'fr'),
                 COALESCE($1->>'frequency', 'monthly'), COALESCE(($1->>'email')::boolean, true),
                 COALESCE(($1->>'sms')::boolean, false), COALESCE($1->>'delivery', 'email'))
             ON CONFLICT (user_id) DO UPDATE SET
                 language = COALESCE($1->>'language', pr.language),
                 notification_frequency = COALESCE($1->>'frequency', pr.notification_frequency),
                 channel_email = COALESCE(($1->>'email')::boolean, pr.channel_email),
                 channel_sms = COALESCE(($1->>'sms')::boolean, pr.channel_sms),
                 document_delivery = COALESCE($1->>'delivery', pr.document_delivery),
                 updated_at = now()
             RETURNING to_jsonb(pr.*) - 'user_id' AS result",
            &params,
            "The preferences could not be saved",
        )?;
        audit(&mut conn, user_id, "change_prefs", saved.clone(), ip)?;
        Ok(saved)
    }

    /// A support request from the investor (§3.1.4).
    pub fn create_support_request(
        &self,
        user_id: &str,
        args: &Value,
        ip: Option<&str>,
    ) -> Result<Value> {
        let subject = enum_arg(args, "subject", &SUPPORT_SUBJECTS)?.unwrap_or("general");
        let message = required_str(args, "message")?;
        if message.chars().count() > MAX_MESSAGE_CHARS {
            return Err(invalid("The message exceeds 5000 characters"));
        }
        let mut conn = self.conn()?;
        let request = fetch_required(
            &mut conn,
            "INSERT INTO dca_support_requests (user_id, subject, message)
             VALUES (($1->>'userId')::uuid, $1->>'subject', $1->>'message')
             RETURNING to_jsonb(dca_support_requests.*) - 'user_id' AS result",
            &json!({ "userId": user_id, "subject": subject, "message": message }),
            "The request could not be saved",
        )?;
        audit(
            &mut conn,
            user_id,
            "contact_support",
            json!({ "requestId": request["id"], "subject": subject }),
            ip,
        )?;
        Ok(request)
    }

    // ----- Management (admin UI and agents) -----------------------------------

    pub fn list_documents(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT COALESCE(jsonb_agg({DOCUMENT_JSON} || jsonb_build_object('name', {NAME_SQL})
                ORDER BY d.period DESC NULLS LAST, d.created_at DESC), '[]') AS result
             FROM dca_documents d
             LEFT JOIN profiles p ON p.id = d.user_id
             LEFT JOIN shareholder_compliance_info c ON c.user_id = d.user_id
             WHERE (($1->>'userId') IS NULL OR d.user_id::text = $1->>'userId')
               AND (($1->>'documentType') IS NULL OR d.document_type = $1->>'documentType')
               AND (($1->>'period') IS NULL OR d.period = ($1->>'period')::date)"
        );
        Ok(fetch(
            &mut conn,
            &sql,
            &json!({
                "userId": str_arg(args, "userId"),
                "documentType": enum_arg(args, "documentType", &DOCUMENT_TYPES)?,
                "period": period_arg(args, "period")?,
            }),
        )?
        .unwrap_or(json!([])))
    }

    /// Deposits a programme document (NAV closing for every subscriber, or a
    /// personal statement) that investors download from the portal.
    pub fn upload_document(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let document_type = enum_arg(args, "documentType", &DOCUMENT_TYPES)?
            .ok_or_else(|| invalid("Missing documentType"))?;
        let file_name = required_str(args, "fileName")?;
        let mime_type = str_arg(args, "mimeType").unwrap_or("application/pdf");
        let content = decode_document(required_str(args, "contentBase64")?, mime_type)?;
        let user_id = str_arg(args, "userId");
        let period = period_arg(args, "period")?;
        if document_type == "statement" && user_id.is_none() {
            return Err(invalid("A statement needs the userId of its subscriber"));
        }
        if document_type == "nav_closing" && period.is_none() {
            return Err(invalid("A NAV closing needs its period"));
        }
        let mut conn = self.conn()?;
        if let Some(user_id) = user_id {
            load_shareholder(&mut conn, user_id)?;
        }
        let title = str_arg(args, "title").unwrap_or(file_name);
        fetch_required(
            &mut conn,
            &format!(
                "WITH d AS (
                    INSERT INTO dca_documents (document_type, period, user_id, title, reference, file_name,
                        mime_type, size_bytes, sha256, content, published, uploaded_by)
                    SELECT $1->>'documentType', ($1->>'period')::date, ($1->>'userId')::uuid, $1->>'title',
                        $1->>'reference', $1->>'fileName', $1->>'mimeType', length(b.content),
                        encode(sha256(b.content), 'hex'), b.content,
                        COALESCE(($1->>'published')::boolean, true), $1->>'actor'
                    FROM (SELECT decode($1->>'content', 'base64') AS content) b
                    RETURNING *)
                 SELECT {DOCUMENT_JSON} AS result FROM d"
            ),
            &json!({
                "documentType": document_type,
                "period": period,
                "userId": user_id,
                "title": title,
                "reference": str_arg(args, "reference"),
                "fileName": file_name,
                "mimeType": mime_type,
                "content": STANDARD.encode(&content),
                "published": bool_arg(args, "published")?,
                "actor": actor(args, default_actor),
            }),
            "The document could not be stored",
        )
    }

    pub fn update_document(&self, args: &Value) -> Result<Value> {
        let id = required_str(args, "id")?;
        let mut conn = self.conn()?;
        fetch_required(
            &mut conn,
            &format!(
                "UPDATE dca_documents d SET
                    title = COALESCE($1->>'title', d.title),
                    reference = COALESCE($1->>'reference', d.reference),
                    published = COALESCE(($1->>'published')::boolean, d.published)
                 WHERE d.id::text = $1->>'id'
                 RETURNING {DOCUMENT_JSON} AS result"
            ),
            &json!({
                "id": id,
                "title": str_arg(args, "title"),
                "reference": str_arg(args, "reference"),
                "published": bool_arg(args, "published")?,
            }),
            "Document not found",
        )
    }

    pub fn delete_document(&self, args: &Value) -> Result<Value> {
        let id = required_str(args, "id")?;
        let mut conn = self.conn()?;
        fetch_required(
            &mut conn,
            "DELETE FROM dca_documents WHERE id::text = $1->>'id'
             RETURNING jsonb_build_object('id', id, 'deleted', true) AS result",
            &json!({ "id": id }),
            "Document not found",
        )
    }

    pub fn list_faq(&self) -> Result<Value> {
        let mut conn = self.conn()?;
        Ok(fetch(
            &mut conn,
            "SELECT COALESCE(jsonb_agg(to_jsonb(q) ORDER BY q.sort_order, q.created_at), '[]') AS result
             FROM dca_faq q",
            &json!({}),
        )?
        .unwrap_or(json!([])))
    }

    pub fn upsert_faq(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let params = json!({
            "id": str_arg(args, "id"),
            "question": str_arg(args, "question"),
            "answer": str_arg(args, "answer"),
            "sortOrder": args.get("sortOrder").and_then(Value::as_i64),
            "published": bool_arg(args, "published")?,
        });
        if params["id"].is_null() {
            required_str(args, "question")?;
            required_str(args, "answer")?;
            return fetch_required(
                &mut conn,
                "INSERT INTO dca_faq (question, answer, sort_order, published)
                 VALUES ($1->>'question', $1->>'answer', COALESCE(($1->>'sortOrder')::int, 0),
                     COALESCE(($1->>'published')::boolean, true))
                 RETURNING to_jsonb(dca_faq.*) AS result",
                &params,
                "The FAQ entry could not be saved",
            );
        }
        fetch_required(
            &mut conn,
            "UPDATE dca_faq q SET
                question = COALESCE($1->>'question', q.question),
                answer = COALESCE($1->>'answer', q.answer),
                sort_order = COALESCE(($1->>'sortOrder')::int, q.sort_order),
                published = COALESCE(($1->>'published')::boolean, q.published)
             WHERE q.id::text = $1->>'id'
             RETURNING to_jsonb(q.*) AS result",
            &params,
            "FAQ entry not found",
        )
    }

    pub fn delete_faq(&self, args: &Value) -> Result<Value> {
        let id = required_str(args, "id")?;
        let mut conn = self.conn()?;
        fetch_required(
            &mut conn,
            "DELETE FROM dca_faq WHERE id::text = $1->>'id'
             RETURNING jsonb_build_object('id', id, 'deleted', true) AS result",
            &json!({ "id": id }),
            "FAQ entry not found",
        )
    }

    pub fn list_support_requests(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT COALESCE(jsonb_agg(to_jsonb(r) || jsonb_build_object('name', {NAME_SQL},
                    'email', COALESCE(c.email, p.email)) ORDER BY r.created_at DESC), '[]') AS result
             FROM dca_support_requests r
             LEFT JOIN profiles p ON p.id = r.user_id
             LEFT JOIN shareholder_compliance_info c ON c.user_id = r.user_id
             WHERE (($1->>'status') IS NULL OR r.status = $1->>'status')
               AND (($1->>'userId') IS NULL OR r.user_id::text = $1->>'userId')"
        );
        Ok(fetch(
            &mut conn,
            &sql,
            &json!({
                "status": enum_arg(args, "status", &SUPPORT_STATUSES)?,
                "userId": str_arg(args, "userId"),
            }),
        )?
        .unwrap_or(json!([])))
    }

    /// Answers (or closes) a support request; the investor sees the answer in the portal.
    pub fn respond_support_request(&self, args: &Value, default_actor: &str) -> Result<Value> {
        let id = required_str(args, "id")?;
        let response = str_arg(args, "response");
        let status =
            enum_arg(args, "status", &SUPPORT_STATUSES)?.unwrap_or(if response.is_some() {
                "answered"
            } else {
                "closed"
            });
        let mut conn = self.conn()?;
        fetch_required(
            &mut conn,
            "UPDATE dca_support_requests r SET
                status = $1->>'status',
                response = COALESCE($1->>'response', r.response),
                responded_by = CASE WHEN ($1->>'response') IS NULL THEN r.responded_by ELSE $1->>'actor' END,
                responded_at = CASE WHEN ($1->>'response') IS NULL THEN r.responded_at ELSE now() END
             WHERE r.id::text = $1->>'id'
             RETURNING to_jsonb(r.*) AS result",
            &json!({
                "id": id,
                "status": status,
                "response": response,
                "actor": actor(args, default_actor),
            }),
            "Support request not found",
        )
    }

    pub fn list_investor_preferences(&self, args: &Value) -> Result<Value> {
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT COALESCE(jsonb_agg(to_jsonb(pr) || jsonb_build_object('name', {NAME_SQL},
                    'email', COALESCE(c.email, p.email)) ORDER BY pr.updated_at DESC), '[]') AS result
             FROM dca_investor_preferences pr
             LEFT JOIN profiles p ON p.id = pr.user_id
             LEFT JOIN shareholder_compliance_info c ON c.user_id = pr.user_id
             WHERE ($1->>'userId') IS NULL OR pr.user_id::text = $1->>'userId'"
        );
        Ok(fetch(
            &mut conn,
            &sql,
            &json!({ "userId": str_arg(args, "userId") }),
        )?
        .unwrap_or(json!([])))
    }

    pub fn list_portal_audit(&self, args: &Value) -> Result<Value> {
        let limit = args
            .get("limit")
            .and_then(Value::as_i64)
            .unwrap_or(200)
            .clamp(1, 1000);
        let mut conn = self.conn()?;
        let sql = format!(
            "SELECT COALESCE(jsonb_agg(x.row ORDER BY x.created_at DESC), '[]') AS result FROM (
                SELECT to_jsonb(a) || jsonb_build_object('name', {NAME_SQL}) AS row, a.created_at
                FROM dca_portal_audit a
                LEFT JOIN profiles p ON p.id = a.user_id
                LEFT JOIN shareholder_compliance_info c ON c.user_id = a.user_id
                WHERE (($1->>'userId') IS NULL OR a.user_id::text = $1->>'userId')
                  AND (($1->>'action') IS NULL OR a.action = $1->>'action')
                ORDER BY a.created_at DESC LIMIT ($1->>'limit')::int) x"
        );
        Ok(fetch(
            &mut conn,
            &sql,
            &json!({
                "userId": str_arg(args, "userId"),
                "action": enum_arg(args, "action", &AUDIT_ACTIONS)?,
                "limit": limit,
            }),
        )?
        .unwrap_or(json!([])))
    }

    /// What a given investor sees in the portal (no audit entry).
    pub fn preview_investor_portal(&self, args: &Value) -> Result<Value> {
        let user_id = required_str(args, "userId")?;
        let mut conn = self.conn()?;
        load_shareholder(&mut conn, user_id)?;
        drop(conn);
        let mut view = self.get_investor_view(user_id)?;
        let documents = self.list_documents(&json!({ "userId": user_id }))?;
        if let Some(map) = view.as_object_mut() {
            map.insert("documents".to_string(), documents);
        }
        Ok(view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn documents_are_decoded_and_checked() {
        let pdf = STANDARD.encode(b"%PDF-1.7 test");
        assert_eq!(
            decode_document(&pdf, "application/pdf").unwrap(),
            b"%PDF-1.7 test"
        );
        let data_url = format!("data:application/pdf;base64,{pdf}");
        assert!(decode_document(&data_url, "application/pdf").is_ok());
        let text = STANDARD.encode(b"hello");
        assert!(decode_document(&text, "application/pdf").is_err());
        assert!(decode_document(&text, "text/plain").is_ok());
        assert!(decode_document("not base64!", "application/pdf").is_err());
    }
}
