use diesel::{connection::SimpleConnection, Connection, PgConnection};
use serde_json::json;
use wealthfolio_storage_postgres::{create_pool, dca::DcaRepository};

/// Run only on an empty, disposable database named orus_reconcile_integration.
#[test]
#[ignore = "requires a disposable PostgreSQL database"]
fn creates_and_matches_bank_entries_atomically() {
    let url = std::env::var("ORUS_TEST_DATABASE_URL").expect("set ORUS_TEST_DATABASE_URL");
    assert!(url.ends_with("/orus_reconcile_integration"), "disposable database required");
    let mut conn = PgConnection::establish(&url).unwrap();
    conn.batch_execute(include_str!("bank_reconciliation_setup.sql")).unwrap();
    conn.batch_execute(
        "CREATE TABLE cash_positions (id serial PRIMARY KEY, revolut_account_id text);
         CREATE TABLE wf_assets (id uuid PRIMARY KEY, kind text, instrument_symbol text, quote_ccy text);
         CREATE TABLE wf_quotes (asset_id uuid, day date, timestamp timestamptz, close numeric, source text);"
    ).unwrap();
    conn.batch_execute(include_str!("../migrations/00000000000017_revolut_transaction_legs/up.sql")).unwrap();
    conn.batch_execute(include_str!("../migrations/00000000000018_bank_reconciliation/up.sql")).unwrap();
    conn.batch_execute(include_str!("../migrations/00000000000019_cash_position_account_unique/up.sql")).unwrap();
    conn.batch_execute(
        "INSERT INTO revolut_transactions (id, revolut_transaction_id, revolut_leg_id, revolut_account_id,
             type, state, amount, currency, completed_at)
         VALUES ('00000000-0000-0000-0000-000000000001', 'out', 'a', 'bank', 'transfer', 'completed', -100, 'GBP', '2026-01-01'),
                ('00000000-0000-0000-0000-000000000002', 'payment', 'a', 'bank', 'transfer', 'completed', 100, 'GBP', '2026-01-15'),
                ('00000000-0000-0000-0000-000000000003', 'refund', 'a', 'bank', 'transfer', 'completed', 30, 'GBP', '2026-01-16'),
                ('00000000-0000-0000-0000-000000000004', 'flow', 'a', 'bank', 'transfer', 'completed', -25, 'GBP', '2026-01-17'),
                ('00000000-0000-0000-0000-000000000005', 'eur', 'a', 'bank', 'transfer', 'completed', -10, 'EUR', '2026-01-18'),
                ('00000000-0000-0000-0000-000000000006', 'concurrent', 'a', 'bank', 'transfer', 'completed', -100, 'GBP', '2026-01-18'),
                ('00000000-0000-0000-0000-000000000009', 'replacement', 'a', 'bank', 'transfer', 'completed', -100, 'GBP', '2026-01-01')"
    ).unwrap();
    let repo = DcaRepository::new(create_pool(&url).unwrap());
    conn.batch_execute(
        "INSERT INTO wf_assets VALUES ('00000000-0000-0000-0000-000000000010', 'FX', 'GBP', 'EUR');
         INSERT INTO wf_quotes VALUES ('00000000-0000-0000-0000-000000000010', '2026-01-16',
                                       '2026-01-16T00:00:00Z', 1.25, 'test');"
    ).unwrap();
    let rate = repo.get_bank_reference_rate(&json!({
        "transactionId":"00000000-0000-0000-0000-000000000005"
    })).unwrap();
    assert_eq!(rate["rate"], "0.80000000000000000000");
    assert_eq!(rate["rateDate"], "2026-01-16");
    let rate_gbp = repo.get_bank_reference_rate(&json!({
        "transactionId":"00000000-0000-0000-0000-000000000001"
    })).unwrap();
    assert_eq!(rate_gbp["rate"], "1");
    let charge = repo.record_charge(&json!({
        "transactionId":"00000000-0000-0000-0000-000000000001",
        "label":"Expense", "amount":60, "allocation":"reinvoiced"
    }), "test").unwrap();
    let charge_id = charge["id"].as_str().unwrap();
    repo.record_charge(&json!({
        "transactionId":"00000000-0000-0000-0000-000000000001",
        "label":"Second expense", "amount":40
    }), "test").unwrap();
    assert!(repo.record_charge(&json!({"label":"Standalone", "amount":1}), "test").is_err());
    assert!(repo.record_charge(&json!({
        "transactionId":"00000000-0000-0000-0000-000000000001",
        "label":"Too much", "amount":1
    }), "test").is_err());
    let payment = repo.record_payment(&json!({
        "transactionId":"00000000-0000-0000-0000-000000000002", "amount":100
    }), "test").unwrap();
    assert_eq!(payment["status"], "unmatched");
    assert!(repo.match_bank_entry(&json!({
        "transactionId":"00000000-0000-0000-0000-000000000002",
        "kind":"charge_reimbursement", "targetId":charge_id, "amount":30
    }), "test").is_err());
    repo.match_bank_entry(&json!({
        "transactionId":"00000000-0000-0000-0000-000000000003",
        "kind":"charge_reimbursement", "targetId":charge_id, "amount":30
    }), "test").unwrap();
    repo.resolve_charge_receivable(&json!({
        "chargeId":charge_id, "resolution":"retained", "reason":"Balance remains due"
    }), "test").unwrap();
    repo.record_internal_flow(&json!({
        "transactionId":"00000000-0000-0000-0000-000000000004",
        "amount":25, "fromPocket":"Bank", "toPocket":"Broker"
    }), "test").unwrap();
    let foreign_charge = repo.record_charge(&json!({
        "transactionId":"00000000-0000-0000-0000-000000000005",
        "label":"Foreign expense", "amount":10, "fxRate":1.0005
    }), "test").unwrap();
    assert_eq!(foreign_charge["amount_gbp"], json!(10.01));
    let charges = repo.list_charges(&json!({})).unwrap();
    let matched = charges.as_array().unwrap().iter().find(|c| c["id"] == charge_id).unwrap();
    assert_eq!(matched["remaining_gbp"], 30);
    assert_eq!(matched["resolution"], "retained");
    assert!(repo.get_alerts().unwrap()["alerts"].is_array());
    assert_eq!(repo.list_internal_flows(&json!({})).unwrap().as_array().unwrap().len(), 1);
    assert_eq!(repo.list_bank_allocations().unwrap().as_array().unwrap().len(), 6);

    let entries = repo.list_bank_allocations().unwrap();
    let original = entries.as_array().unwrap().iter().find(|e| e["charge_id"] == charge_id && e["kind"] == "charge_debit").unwrap();
    let event_id = original["id"].as_str().unwrap();
    assert!(repo.replace_bank_entry(&json!({
        "eventId":event_id, "transactionId":"00000000-0000-0000-0000-000000000004",
        "reason":"Wrong date"
    }), "test").is_err());
    assert!(repo.list_bank_allocations().unwrap().as_array().unwrap().iter()
        .any(|e| e["id"] == event_id && e["active"] == true));
    let replacement = repo.replace_bank_entry(&json!({
        "eventId":event_id, "transactionId":"00000000-0000-0000-0000-000000000009",
        "reason":"Correct bank line"
    }), "test").unwrap();
    assert_eq!(replacement["replaces_id"], event_id);
    assert!(repo.list_bank_allocations().unwrap().as_array().unwrap().iter()
        .any(|e| e["id"] == event_id && e["active"] == false));

    let (locked_tx, locked_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let first_url = url.clone();
    let first = std::thread::spawn(move || {
        let mut conn = PgConnection::establish(&first_url).unwrap();
        conn.batch_execute("BEGIN; INSERT INTO bank_reconciliation_events
            (transaction_id, kind, charge_id, amount, amount_gbp, actor)
            VALUES ('00000000-0000-0000-0000-000000000006', 'charge_debit',
                    '00000000-0000-0000-0000-000000000007', 70, 70, 'test');").unwrap();
        locked_tx.send(()).unwrap();
        release_rx.recv().unwrap();
        conn.batch_execute("COMMIT").unwrap();
    });
    locked_rx.recv().unwrap();
    let second_url = url.clone();
    let second = std::thread::spawn(move || {
        let mut conn = PgConnection::establish(&second_url).unwrap();
        conn.batch_execute("INSERT INTO bank_reconciliation_events
            (transaction_id, kind, charge_id, amount, amount_gbp, actor)
            VALUES ('00000000-0000-0000-0000-000000000006', 'charge_debit',
                    '00000000-0000-0000-0000-000000000008', 70, 70, 'test');").is_err()
    });
    std::thread::sleep(std::time::Duration::from_millis(100));
    release_tx.send(()).unwrap();
    first.join().unwrap();
    assert!(second.join().unwrap(), "concurrent over-allocation must be rejected");
}
