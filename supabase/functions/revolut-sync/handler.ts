import { createClient } from 'https://esm.sh/@supabase/supabase-js@2.57.4';
import {
  advanceTransactionPages,
  newPaginationCursor,
  RevolutRangeTimeout,
  type PaginationCursor,
} from "./pagination.ts";

const corsHeaders = {
  'Access-Control-Allow-Origin': '*',
  'Access-Control-Allow-Headers': 'authorization, x-client-info, apikey, content-type',
};

interface RevolutAccount {
  id: string;
  name?: string | null;
  balance: number;
  currency: string;
  state: string;
}

interface RevolutTransaction {
  id: string;
  type: string;
  state: string;
  request_id?: string;
  created_at: string;
  updated_at: string;
  completed_at?: string;
  legs: Array<{
    leg_id: string;
    amount: number;
    currency: string;
    account_id: string;
    balance?: number;
    description?: string;
    merchant?: {
      name?: string;
      category?: string;
    };
  }>;
}

interface SyncProgress {
  pagination: PaginationCursor;
  conflicts: string[];
  transactionsSynced: number;
}

// The Business API lives on b2b.revolut.com even if REVOLUT_API_URL points at the UI host.
function resolveApiBase(base: string): string {
  const b = base.replace(/\/+$/, '');
  if (b.includes('sandbox-business.revolut.com') || b.includes('sandbox-b2b.revolut.com')) {
    return 'https://sandbox-b2b.revolut.com';
  }
  if (b.includes('business.revolut.com') || b.includes('b2b.revolut.com')) {
    return 'https://b2b.revolut.com';
  }
  return b;
}

// Accounts/Transactions API keys require Ed25519 request signing (PKCS#8 PEM private key).
async function importSigningKey(pem: string): Promise<CryptoKey> {
  const b64 = pem.replace(/-----[^-]+-----/g, '').replace(/\s+/g, '');
  const der = Uint8Array.from(atob(b64), (c) => c.charCodeAt(0));
  return crypto.subtle.importKey('pkcs8', der, { name: 'Ed25519' }, false, ['sign']);
}

export async function handleSync(req: Request): Promise<Response> {
  if (req.method === 'OPTIONS') {
    return new Response(null, { headers: corsHeaders });
  }

  const supabaseUrl = Deno.env.get('SUPABASE_URL')!;
  const supabaseServiceKey = Deno.env.get('SUPABASE_SERVICE_ROLE_KEY')!;
  const supabase = createClient(supabaseUrl, supabaseServiceKey);
  let syncLogId: string | null = null;
  let leaseToken: string | null = null;
  const saveProgress = async (state: SyncProgress | null, release: boolean, complete: boolean) => {
    const { error } = await supabase.rpc('save_revolut_sync', {
      p_token: leaseToken, p_state: state, p_release: release, p_complete: complete,
    });
    if (error) throw new Error("Impossible de sauvegarder l'avancement de la synchronisation Revolut");
    if (release || complete) leaseToken = null;
  };

  try {
    const revolutApiUrl = resolveApiBase(Deno.env.get('REVOLUT_API_URL')!);

    // Créer un log de synchronisation
    const { data: syncLog, error: syncLogError } = await supabase
      .from('revolut_sync_log')
      .insert({
        sync_type: 'full',
        status: 'running',
        started_at: new Date().toISOString(),
      })
      .select()
      .single();

    if (syncLogError) throw syncLogError;
    syncLogId = syncLog.id;

    console.log('Starting Revolut sync...');

    const apiKey = Deno.env.get('REVOLUT_API_KEY');
    if (!apiKey) throw new Error('REVOLUT_API_KEY is not configured.');
    const signingKeyPem = Deno.env.get('REVOLUT_SIGNING_PRIVATE_KEY');
    const signingKey = signingKeyPem ? await importSigningKey(signingKeyPem) : null;

    const revolutGet = async (path: string, query = '') => {
      const headers: Record<string, string> = { Authorization: `Bearer ${apiKey}` };
      if (signingKey) {
        const timestamp = Date.now().toString();
        const sig = await crypto.subtle.sign('Ed25519', signingKey, new TextEncoder().encode(timestamp + 'GET' + path + query));
        headers['Revolut-Api-Timestamp'] = timestamp;
        headers['Revolut-Api-Signature'] = btoa(String.fromCharCode(...new Uint8Array(sig)));
      }
      return fetch(`${revolutApiUrl}${path}${query ? `?${query}` : ''}`, {
        headers, signal: AbortSignal.timeout(10000),
      });
    };

    let accountsSynced = 0;
    let transactionsSynced = 0;

    // Récupérer les comptes
    console.log('Fetching Revolut accounts...');
    const accountsResponse = await revolutGet('/api/1.0/accounts');

    if (!accountsResponse.ok) {
      throw new Error(`Revolut a refusé la récupération des comptes (${accountsResponse.status})`);
    }

    const accounts: RevolutAccount[] = await accountsResponse.json();
    console.log(`Found ${accounts.length} accounts`);

    const unnamedAccountIds = accounts
      .filter((account) => !account.name?.trim())
      .map((account) => account.id);
    const existingNames = new Map<string, string>();
    if (unnamedAccountIds.length > 0) {
      const { data, error } = await supabase
        .from('revolut_accounts')
        .select('revolut_account_id,name')
        .in('revolut_account_id', unnamedAccountIds);
      if (error) throw new Error("Impossible de récupérer les noms des comptes Revolut");
      for (const row of data) {
        if (row.name?.trim()) existingNames.set(row.revolut_account_id, row.name);
      }
    }

    // Stocker les comptes
    for (const account of accounts) {
      account.name = account.name?.trim() || existingNames.get(account.id) || account.currency;
      const { error } = await supabase
        .from('revolut_accounts')
        .upsert({
          revolut_account_id: account.id,
          name: account.name,
          currency: account.currency,
          balance: account.balance,
          state: account.state,
          last_synced_at: new Date().toISOString(),
        }, {
          onConflict: 'revolut_account_id',
        });

      if (error) {
        throw new Error("Impossible d'enregistrer un compte Revolut");
      } else {
        accountsSynced++;
      }
    }

    // Retrieve all available history, including every leg of each transaction.
    console.log('Fetching Revolut transactions...');
    const token = crypto.randomUUID();
    const initial: SyncProgress = {
      pagination: newPaginationCursor(), conflicts: [], transactionsSynced: 0,
    };
    const { data: saved, error: acquireError } = await supabase.rpc('acquire_revolut_sync', {
      p_token: token, p_initial: initial,
    });
    if (acquireError || !saved) throw new Error("Une synchronisation Revolut est déjà en cours ou son état est inaccessible");
    leaseToken = token;
    const progress = saved as SyncProgress;
    const deadline = Date.now() + 20000;
    await advanceTransactionPages<RevolutTransaction>(
      progress.pagination,
      async (to, count, from) => {
        const query = new URLSearchParams({ to, count: String(count) }).toString();
        const rangeQuery = from ? `${query}&${new URLSearchParams({ from })}` : query;
        let response: Response;
        try {
          response = await revolutGet('/api/1.0/transactions', rangeQuery);
        } catch (error) {
          if (error instanceof DOMException && (error.name === 'TimeoutError' || error.name === 'AbortError')) {
            throw new RevolutRangeTimeout("Délai Revolut dépassé");
          }
          throw error;
        }
        if (response.status === 504) throw new RevolutRangeTimeout("Délai Revolut dépassé");
        if (!response.ok) throw new Error(`Revolut a refusé la récupération des transactions (${response.status})`);
        const page: unknown = await response.json();
        if (!Array.isArray(page)) throw new Error("Réponse Revolut de transactions invalide");
        return page as RevolutTransaction[];
      },
      async (transactions) => {
        const conflicts = new Set(progress.conflicts);
        let pageSynced = 0;
        for (let offset = 0; offset < transactions.length; offset += 100) {
          const batch = transactions.slice(offset, offset + 100);
          const { data, error } = await supabase.rpc('sync_revolut_transactions', {
            p_transactions: batch,
          });
          if (error) throw new Error("Impossible d'enregistrer des transactions Revolut");
          if (!Array.isArray(data) || data.length !== batch.length) {
            throw new Error("Résultat de synchronisation Revolut invalide");
          }
          for (let i = 0; i < batch.length; i++) {
            if (data[i]?.status === 'ambiguous' || data[i]?.status === 'changed') {
              conflicts.add(batch[i].id);
            } else if (data[i]?.status === 'synced') {
              pageSynced++;
            } else if (data[i]?.status !== 'skipped') {
              throw new Error("Résultat de synchronisation Revolut invalide");
            }
          }
        }
        progress.conflicts = Array.from(conflicts);
        progress.transactionsSynced += pageSynced;
      },
      () => saveProgress(progress, false, false),
      () => Date.now() < deadline,
    );
    transactionsSynced = progress.transactionsSynced;
    if (progress.pagination.ranges.length > 0) {
      const { error } = await supabase.from('revolut_sync_log').update({
        status: 'partial', completed_at: new Date().toISOString(),
        accounts_synced: accountsSynced, transactions_synced: transactionsSynced,
      }).eq('id', syncLogId);
      if (error) throw new Error("Impossible d'enregistrer l'avancement Revolut");
      await saveProgress(null, true, false);
      return new Response(JSON.stringify({ success: false, incomplete: true }), {
        headers: { ...corsHeaders, 'Content-Type': 'application/json' }, status: 200,
      });
    }
    const { data: unidentified, count: unidentifiedCount, error: unidentifiedError } = await supabase
      .from('revolut_transactions')
      .select('revolut_transaction_id', { count: 'exact' })
      .is('revolut_leg_id', null)
      .limit(30);
    if (unidentifiedError || unidentifiedCount === null) {
      throw new Error("Impossible de vérifier l'historique Revolut existant");
    }
    if (progress.conflicts.length > 0 || unidentifiedCount > 0) {
      const references = new Set([...progress.conflicts, ...unidentified.map((row) => row.revolut_transaction_id)]);
      await saveProgress(null, false, true);
      throw new Error(
        `Synchronisation incomplète : ${unidentifiedCount} ancienne(s) transaction(s) non identifiée(s), `
        + `${progress.conflicts.length} transaction(s) ambiguë(s) ou modifiée(s). Références : ${Array.from(references).slice(0, 30).join(', ')}`,
      );
    }

    // Mettre à jour les positions cash
    console.log('Updating cash positions...');
    const valuationWarnings: Array<{ accountName: string; currency: string; reason: string }> = [];
    for (const account of accounts) {
      let rate = 1;
      if (account.currency !== 'EUR' && account.balance !== 0) {
        const { data, error } = await supabase.rpc('orus_reference_rate', {
          p_from: account.currency,
          p_to: 'EUR',
          p_date: new Date().toISOString().slice(0, 10),
        });
        if (error || !Array.isArray(data)) {
          throw new Error(`Impossible de vérifier le taux de change pour ${account.currency}`);
        }
        if (data.length === 0) {
          valuationWarnings.push({
            accountName: account.name || account.currency,
            currency: account.currency,
            reason: 'valuation_unavailable',
          });
          continue;
        }
        rate = Number(data[0].rate);
        if (!Number.isFinite(rate) || rate <= 0) {
          throw new Error(`Taux de change invalide pour ${account.currency}`);
        }
      }
      const valueEur = account.balance * rate;

      const { error } = await supabase
        .from('cash_positions')
        .upsert({
          revolut_account_id: account.id,
          currency: account.currency,
          value_eur: valueEur,
          quantity: account.balance,
          price: 1,
          type: 'Cash',
          symbol: account.currency,
          source: 'Revolut',
          sync_source: 'revolut_api',
          notes: `Revolut ${account.name}`,
        }, {
          onConflict: 'revolut_account_id',
        });
      if (error) throw new Error("Impossible d'enregistrer une position de trésorerie Revolut");
    }

    const { data: balanceWarnings, error: balanceError } = await supabase.rpc(
      'revolut_balance_warnings',
      { p_accounts: accounts.map((account) => account.id) },
    );
    if (balanceError || !Array.isArray(balanceWarnings)) {
      throw new Error("Impossible de vérifier les derniers soldes Revolut");
    }

    await saveProgress(null, false, true);
    const { error: logError } = await supabase
      .from('revolut_sync_log')
      .update({
        status: 'completed',
        completed_at: new Date().toISOString(),
        accounts_synced: accountsSynced,
        transactions_synced: transactionsSynced,
      })
      .eq('id', syncLogId);
    if (logError) throw new Error("Impossible de confirmer la synchronisation Revolut");

    console.log(`Sync completed: ${accountsSynced} accounts, ${transactionsSynced} transactions`);

    return new Response(
      JSON.stringify({
        success: true,
        accounts_synced: accountsSynced,
        transactions_synced: transactionsSynced,
        balance_warnings: [...balanceWarnings, ...valuationWarnings],
        message: 'Revolut data synchronized successfully',
      }),
      {
        headers: { ...corsHeaders, 'Content-Type': 'application/json' },
        status: 200,
      }
    );

  } catch (error) {
    console.error('Revolut synchronization failed');
    const message = error instanceof Error ? error.message : 'Erreur de synchronisation Revolut';
    if (leaseToken) {
      try {
        await saveProgress(null, true, false);
      } catch {
        console.error('Unable to release the Revolut synchronization lease');
      }
    }

    // Ne pas laisser le log bloqué en "running"
    if (syncLogId) {
      const { error: logError } = await supabase
        .from('revolut_sync_log')
        .update({ status: 'failed', completed_at: new Date().toISOString(), error_message: 'Synchronisation Revolut incomplète' })
        .eq('id', syncLogId);
      if (logError) console.error('Unable to mark the Revolut synchronization as failed');
    }

    return new Response(
      JSON.stringify({
        success: false,
        error: message,
      }),
      {
        headers: { ...corsHeaders, 'Content-Type': 'application/json' },
        status: 500,
      }
    );
  }
}
