import { serve } from "https://deno.land/std@0.168.0/http/server.ts";
import { createClient } from 'https://esm.sh/@supabase/supabase-js@2.57.4';

const corsHeaders = {
  'Access-Control-Allow-Origin': '*',
  'Access-Control-Allow-Headers': 'authorization, x-client-info, apikey, content-type',
};

interface RevolutAccount {
  id: string;
  name: string;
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

serve(async (req) => {
  if (req.method === 'OPTIONS') {
    return new Response(null, { headers: corsHeaders });
  }

  const supabaseUrl = Deno.env.get('SUPABASE_URL')!;
  const supabaseServiceKey = Deno.env.get('SUPABASE_SERVICE_ROLE_KEY')!;
  const supabase = createClient(supabaseUrl, supabaseServiceKey);
  let syncLogId: string | null = null;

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

    // Récupérer le token d'accès
    const { data: tokenData, error: tokenError } = await supabase
      .from('revolut_auth_tokens')
      .select('*')
      .order('created_at', { ascending: false })
      .limit(1)
      .single();

    if (tokenError || !tokenData) {
      throw new Error('No valid Revolut token found. Please authenticate first.');
    }

    // Vérifier si le token expire dans moins de 5 minutes et le rafraîchir si nécessaire
    const expiresAt = new Date(tokenData.expires_at);
    const now = new Date();
    const fiveMinutesFromNow = new Date(now.getTime() + 5 * 60 * 1000);

    let accessToken = tokenData.access_token;

    if (expiresAt < fiveMinutesFromNow) {
      console.log('Access token expires soon or is expired, refreshing...');

      try {
        const refreshResponse = await fetch(`${supabaseUrl}/functions/v1/revolut-refresh-token`, {
          method: 'POST',
          headers: {
            'Authorization': `Bearer ${supabaseServiceKey}`,
            'Content-Type': 'application/json',
          },
        });

        if (!refreshResponse.ok) {
          const errorText = await refreshResponse.text();
          throw new Error(`Failed to refresh token: ${errorText}`);
        }

        const refreshData = await refreshResponse.json();
        accessToken = refreshData.access_token;
        console.log('Token successfully refreshed, new expiration:', refreshData.expires_at);
      } catch (refreshError) {
        console.error('Token refresh failed:', refreshError);
        throw new Error('Failed to refresh Revolut token. Please re-authenticate.');
      }
    } else {
      console.log('Access token is still valid');
    }
    let accountsSynced = 0;
    let transactionsSynced = 0;

    // Récupérer les comptes
    console.log('Fetching Revolut accounts...');
    const accountsResponse = await fetch(`${revolutApiUrl}/api/1.0/accounts`, {
      headers: {
        'Authorization': `Bearer ${accessToken}`,
        'Content-Type': 'application/json',
      },
    });

    if (!accountsResponse.ok) {
      const error = await accountsResponse.text();
      throw new Error(`Failed to fetch accounts: ${accountsResponse.status} - ${error}`);
    }

    const accounts: RevolutAccount[] = await accountsResponse.json();
    console.log(`Found ${accounts.length} accounts`);

    // Stocker les comptes
    for (const account of accounts) {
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
        console.error(`Failed to store account ${account.id}:`, error);
      } else {
        accountsSynced++;
      }
    }

    // Récupérer les transactions (90 derniers jours)
    console.log('Fetching Revolut transactions...');
    const fromDate = new Date();
    fromDate.setDate(fromDate.getDate() - 90);

    for (const account of accounts) {
      const transactionsResponse = await fetch(
        `${revolutApiUrl}/api/1.0/transactions?from=${fromDate.toISOString()}&to=${new Date().toISOString()}`,
        {
          headers: {
            'Authorization': `Bearer ${accessToken}`,
            'Content-Type': 'application/json',
          },
        }
      );

      if (!transactionsResponse.ok) {
        console.error(`Failed to fetch transactions for account ${account.id}`);
        continue;
      }

      const transactions: RevolutTransaction[] = await transactionsResponse.json();
      console.log(`Found ${transactions.length} transactions for account ${account.name}`);

      // Stocker les transactions
      for (const transaction of transactions) {
        if (transaction.state !== 'completed') continue;

        for (const leg of transaction.legs) {
          const { error } = await supabase
            .from('revolut_transactions')
            .upsert({
              revolut_transaction_id: transaction.id,
              revolut_account_id: leg.account_id,
              type: transaction.type,
              state: transaction.state,
              currency: leg.currency,
              amount: leg.amount,
              description: leg.description || null,
              merchant_name: leg.merchant?.name || null,
              merchant_category: leg.merchant?.category || null,
              completed_at: transaction.completed_at || null,
              balance_after: leg.balance || null,
            }, {
              onConflict: 'revolut_transaction_id',
            });

          if (error) {
            console.error(`Failed to store transaction ${transaction.id}:`, error);
          } else {
            transactionsSynced++;
          }
        }
      }
    }

    // Mettre à jour les positions cash
    console.log('Updating cash positions...');
    for (const account of accounts) {
      const { data: exchangeRate } = await supabase
        .from('exchange_rates')
        .select('rate')
        .eq('base_currency', 'EUR')
        .eq('target_currency', account.currency)
        .order('date', { ascending: false })
        .limit(1)
        .single();

      const rate = exchangeRate?.rate || 1;
      const valueEur = account.balance / rate;

      await supabase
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
    }

    await supabase
      .from('revolut_sync_log')
      .update({
        status: 'completed',
        completed_at: new Date().toISOString(),
        accounts_synced: accountsSynced,
        transactions_synced: transactionsSynced,
      })
      .eq('id', syncLogId);

    console.log(`Sync completed: ${accountsSynced} accounts, ${transactionsSynced} transactions`);

    return new Response(
      JSON.stringify({
        success: true,
        accounts_synced: accountsSynced,
        transactions_synced: transactionsSynced,
        message: 'Revolut data synchronized successfully',
      }),
      {
        headers: { ...corsHeaders, 'Content-Type': 'application/json' },
        status: 200,
      }
    );

  } catch (error) {
    console.error('Error in revolut-sync:', error);

    // Ne pas laisser le log bloqué en "running"
    if (syncLogId) {
      await supabase
        .from('revolut_sync_log')
        .update({ status: 'failed', completed_at: new Date().toISOString(), error_message: error.message })
        .eq('id', syncLogId);
    }

    return new Response(
      JSON.stringify({
        success: false,
        error: error.message,
      }),
      {
        headers: { ...corsHeaders, 'Content-Type': 'application/json' },
        status: 500,
      }
    );
  }
});
