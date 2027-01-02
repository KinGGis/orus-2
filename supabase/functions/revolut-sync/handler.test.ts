import { assertEquals } from "https://deno.land/std@0.168.0/testing/asserts.ts";
import { handleSync } from "./handler.ts";

Deno.test("returns both legs and balance warnings, and reports storage failures", async () => {
  const keys = ["SUPABASE_URL", "SUPABASE_SERVICE_ROLE_KEY", "REVOLUT_API_URL", "REVOLUT_API_KEY", "REVOLUT_SIGNING_PRIVATE_KEY"];
  const previous = new Map(keys.map((key) => [key, Deno.env.get(key)]));
  Deno.env.set("SUPABASE_URL", "http://supabase.test");
  Deno.env.set("SUPABASE_SERVICE_ROLE_KEY", "test-key");
  Deno.env.set("REVOLUT_API_URL", "http://revolut.test");
  Deno.env.set("REVOLUT_API_KEY", "test-key");
  Deno.env.delete("REVOLUT_SIGNING_PRIVATE_KEY");

  const originalFetch = globalThis.fetch;
  let failBatch = false;
  let logStatus = "";
  let receivedLegs = 0;
  let progress: unknown = null;
  let lease: string | null = null;
  let resumeMode = false;
  let pauseAfterCheckpoint = false;
  let clockOffset = 0;
  let accounts: Array<{ id: string; name?: string | null; currency: string; balance: number; state: string }> = [
    { id: "account-a", name: "Test", currency: "EUR", balance: 0, state: "active" },
  ];
  let existingNames: Array<{ revolut_account_id: string; name: string }> = [];
  let failNames = false;
  let storedAccounts: Array<{ revolut_account_id: string; name: string }> = [];
  let cashNotes: string[] = [];
  let cashValues: number[] = [];
  const originalNow = Date.now;
  const history = Array.from({ length: 1001 }, (_, index) => ({
    id: `transaction-${index}`, type: "transfer", state: "completed",
    created_at: new Date(Date.parse("2025-01-02T00:00:00Z") - index * 1000).toISOString(),
    completed_at: "2025-01-02T00:00:00Z",
    legs: [{ leg_id: `leg-${index}`, account_id: "account-a", amount: 1, currency: "EUR" }],
  }));
  const warning = { accountName: "Test", currency: "EUR", reason: "mismatch" };
  const json = (body: unknown, init: ResponseInit = {}) => {
    const headers = new Headers(init.headers);
    headers.set("content-type", "application/json");
    return new Response(JSON.stringify(body), { ...init, headers });
  };

  globalThis.fetch = async (input, init) => {
    const req = new Request(input, init);
    const url = new URL(req.url);
    if (url.pathname === "/api/1.0/accounts") {
      return json(accounts);
    }
    if (url.pathname === "/api/1.0/transactions") {
      if (resumeMode) {
        const to = url.searchParams.get("to")!;
        return json(history.filter((item) => item.created_at < to).slice(0, 1000));
      }
      return json([{
        id: "transaction-a", type: "transfer", state: "completed",
        created_at: "2020-01-01T10:00:00Z", completed_at: "2020-01-01T10:01:00Z",
        legs: [
          { leg_id: "leg-a", account_id: "account-a", amount: -10, currency: "EUR", balance: 0 },
          { leg_id: "leg-b", account_id: "account-b", amount: 10, currency: "EUR", balance: 10 },
        ],
      }]);
    }
    if (url.pathname.endsWith("/rpc/sync_revolut_transactions")) {
      const body = await req.json();
      receivedLegs = body.p_transactions[0].legs.length;
      return failBatch ? json({ message: "simulated failure" }, { status: 500 })
                       : json(body.p_transactions.map(() => ({ status: "synced" })));
    }
    if (url.pathname.endsWith("/rpc/acquire_revolut_sync")) {
      const body = await req.json();
      if (lease) return json({ message: "already running" }, { status: 409 });
      lease = body.p_token;
      progress ??= body.p_initial;
      return json(progress);
    }
    if (url.pathname.endsWith("/rpc/save_revolut_sync")) {
      const body = await req.json();
      if (lease !== body.p_token) return json({ message: "lease lost" }, { status: 409 });
      if (body.p_complete) progress = null;
      else if (body.p_state) progress = body.p_state;
      if (pauseAfterCheckpoint && body.p_state) {
        clockOffset = 30000;
        pauseAfterCheckpoint = false;
      }
      if (body.p_complete || body.p_release) lease = null;
      return new Response(null, { status: 204 });
    }
    if (url.pathname.endsWith("/rpc/revolut_balance_warnings")) return json([warning]);
    if (url.pathname.endsWith("/rpc/orus_reference_rate")) {
      const body = await req.json();
      return json(body.p_from === "GBP" ? [{ rate: 1.2 }] : []);
    }
    if (url.pathname.endsWith("/revolut_transactions")) {
      return json([], { headers: { "content-range": "*/0" } });
    }
    if (url.pathname.endsWith("/exchange_rates")) return json({ rate: 1 });
    if (url.pathname.endsWith("/revolut_sync_log")) {
      if (req.method === "POST") return json({ id: "test-log" }, { status: 201 });
      const body = await req.json();
      const allowed = ["status", "completed_at", "accounts_synced", "transactions_synced", "error_message"];
      if (Object.keys(body).some((key) => !allowed.includes(key))) {
        return json({ message: "unknown log column" }, { status: 400 });
      }
      logStatus = body.status;
      return new Response(null, { status: 204 });
    }
    if (url.pathname.endsWith("/revolut_accounts")) {
      if (req.method === "GET") {
        return failNames ? json({ message: "simulated failure" }, { status: 500 }) : json(existingNames);
      }
      const body = await req.json();
      if (!body.name) return json({ message: "name is required" }, { status: 400 });
      storedAccounts.push(body);
      return new Response(null, { status: 201 });
    }
    if (url.pathname.endsWith("/cash_positions")) {
      const body = await req.json();
      cashNotes.push(body.notes);
      cashValues.push(body.value_eur);
      return new Response(null, { status: 201 });
    }
    return json({ error: `Unexpected mock route: ${url.pathname}` }, { status: 404 });
  };

  try {
    const success = await handleSync(new Request("http://local.test", { method: "POST" }));
    const payload = await success.json();
    assertEquals(success.status, 200);
    assertEquals(payload.transactions_synced, 1);
    assertEquals(payload.balance_warnings, [warning]);
    assertEquals(receivedLegs, 2);
    assertEquals(logStatus, "completed");

    accounts = [
      { id: "account-a", name: null, currency: "EUR", balance: 0, state: "active" },
      { id: "account-b", currency: "GBP", balance: 10, state: "active" },
      { id: "account-c", name: "  ", currency: "USD", balance: 0, state: "active" },
      { id: "account-d", name: "Named", currency: "EUR", balance: 0, state: "active" },
      { id: "account-e", currency: "LINK", balance: 2, state: "active" },
    ];
    existingNames = [{ revolut_account_id: "account-a", name: "Existing" }];
    storedAccounts = [];
    cashNotes = [];
    cashValues = [];
    const unnamed = await handleSync(new Request("http://local.test", { method: "POST" }));
    assertEquals(unnamed.status, 200);
    assertEquals(storedAccounts.map(({ name }) => name), ["Existing", "GBP", "USD", "Named", "LINK"]);
    assertEquals(cashNotes, ["Revolut Existing", "Revolut GBP", "Revolut USD", "Revolut Named"]);
    assertEquals(cashValues, [0, 12, 0, 0]);
    assertEquals((await unnamed.json()).balance_warnings, [
      warning, { accountName: "LINK", currency: "LINK", reason: "valuation_unavailable" },
    ]);

    failNames = true;
    const lookupFailure = await handleSync(new Request("http://local.test", { method: "POST" }));
    assertEquals(lookupFailure.status, 500);
    assertEquals((await lookupFailure.json()).error, "Impossible de récupérer les noms des comptes Revolut");
    failNames = false;

    failBatch = true;
    const failure = await handleSync(new Request("http://local.test", { method: "POST" }));
    assertEquals(failure.status, 500);
    assertEquals((await failure.json()).success, false);
    assertEquals(logStatus, "failed");

    failBatch = false;
    progress = null;
    resumeMode = true;
    pauseAfterCheckpoint = true;
    Date.now = () => originalNow() + clockOffset;
    const partial = await handleSync(new Request("http://local.test", { method: "POST" }));
    assertEquals((await partial.json()).incomplete, true);
    assertEquals(logStatus, "partial");
    const resumed = await handleSync(new Request("http://local.test", { method: "POST" }));
    const resumedPayload = await resumed.json();
    assertEquals(resumedPayload.success, true);
    assertEquals(resumedPayload.transactions_synced, 1001);
    assertEquals(progress, null);
  } finally {
    globalThis.fetch = originalFetch;
    Date.now = originalNow;
    for (const [key, value] of previous) {
      if (value === undefined) Deno.env.delete(key);
      else Deno.env.set(key, value);
    }
  }
});
