/**
 * AccountingTreasuryView - Treasury/Cash management view
 * Shows currency balances from Revolut accounts, cash flow charts, and treasury analysis
 */
import { useMemo, useState } from "react";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@wealthfolio/ui/components/ui/card";
import { Badge } from "@wealthfolio/ui/components/ui/badge";
import { Button } from "@wealthfolio/ui/components/ui/button";
import { Skeleton } from "@wealthfolio/ui/components/ui/skeleton";
import { AmountDisplay, worldCurrencies } from "@wealthfolio/ui";
import {
  PieChart,
  Pie,
  Cell,
  ResponsiveContainer,
  BarChart,
  Bar,
  XAxis,
  YAxis,
  CartesianGrid,
  Tooltip,
  Legend,
  AreaChart,
  Area,
} from "recharts";
import { Wallet, DollarSign, Euro, Coins, RefreshCw, CheckCircle, XCircle, Loader2, Landmark } from "lucide-react";
import { format } from "date-fns";
import { fr } from "date-fns/locale";
import { toast } from "sonner";
import { useQuery } from "@tanstack/react-query";
import { formatBalanceWarnings } from "@/features/orus-integration/revolut-sync";
import { orusReferenceRates } from "@/features/orus-integration/supabase-client";
import type { OrusRevolutAccount, OrusRevolutTransaction } from "@/features/orus-integration/types";
import { useSettingsContext } from "@/lib/settings-provider";
import { balancesMatchHistory, convertAmounts, fetchReferenceRates, historicalBalances, monthEnds } from "./treasury-consolidation";

import { 
  useOrusRevolutAccounts, 
  useOrusRevolutTransactions,
  useRevolutConnection,
  useRevolutSync,
} from "@/features/orus-integration";

// =====================================================
// TYPES
// =====================================================

interface CurrencyBalance {
  currency: string;
  balance: number;
}

interface CashFlowData {
  month: string;
  inflows: number;
  outflows: number;
  net: number;
}

interface TrendData {
  month: string;
  balance: number;
}

// =====================================================
// CONSTANTS
// =====================================================

const CURRENCY_CONFIG: Record<string, { icon: React.ReactNode; color: string; label: string }> = {
  EUR: { icon: <Euro className="h-5 w-5" />, color: "#3b82f6", label: "Euro" },
  USD: { icon: <DollarSign className="h-5 w-5" />, color: "#10b981", label: "US Dollar" },
  XOF: { icon: <Coins className="h-5 w-5" />, color: "#f59e0b", label: "CFA Franc" },
  GBP: { icon: <Coins className="h-5 w-5" />, color: "#8b5cf6", label: "British Pound" },
};

const CHART_COLORS = ["#3b82f6", "#10b981", "#f59e0b", "#ef4444", "#8b5cf6", "#ec4899"];
const FIAT_CURRENCIES = new Set(worldCurrencies.map(({ value }) => value));

// =====================================================
// HELPER FUNCTIONS
// =====================================================

const formatCompactCurrency = (value: number): string => {
  if (Math.abs(value) >= 1000000) {
    return `${(value / 1000000).toFixed(1)}M`;
  }
  if (Math.abs(value) >= 1000) {
    return `${(value / 1000).toFixed(0)}k`;
  }
  return value.toFixed(0);
};

const formatExactCurrency = (value: number, currency: string): string =>
  new Intl.NumberFormat("fr-FR", { style: "currency", currency }).format(value);

// =====================================================
// COMPONENTS
// =====================================================

function CurrencyBalanceCard({ balance }: { balance: CurrencyBalance }) {
  const config = CURRENCY_CONFIG[balance.currency] || { icon: <Coins className="h-5 w-5" />, color: "#6b7280", label: balance.currency };
  
  return (
    <Card className="bg-card/50 border-border/50 hover:shadow-md transition-shadow">
      <CardContent className="pt-5">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-3">
            <div 
              className="p-2.5 rounded-lg"
              style={{ backgroundColor: `${config.color}20`, color: config.color }}
            >
              {config.icon}
            </div>
            <div>
              <p className="text-sm font-medium text-muted-foreground">{config.label}</p>
              <p className="text-2xl font-bold">
                <AmountDisplay value={balance.balance} currency={balance.currency} />
              </p>
            </div>
          </div>
        </div>
      </CardContent>
    </Card>
  );
}

function CurrencyDistributionChart({ balances, currency, consolidated = false }: { balances: { name: string; balance: number }[]; currency: string; consolidated?: boolean }) {
  const data = balances.filter((b) => b.balance > 0).map((b, index) => ({
    name: b.name,
    value: b.balance,
    color: CHART_COLORS[index % CHART_COLORS.length],
  }));
  const hasNegative = balances.some((b) => b.balance < 0);

  return (
    <Card className="bg-card/50 border-border/50">
      <CardHeader>
        <CardTitle className="text-base">{consolidated ? "Répartition par devise" : `Répartition des comptes en ${currency}`}</CardTitle>
        <CardDescription>{consolidated ? `Soldes convertis en ${currency}` : "Soldes des comptes dans la devise sélectionnée"}</CardDescription>
      </CardHeader>
      <CardContent className="h-64">
        {hasNegative ? <p>Répartition indisponible : un compte a un solde négatif.</p> : data.length === 0 ? <p>Aucun solde positif dans cette devise.</p> :
        <ResponsiveContainer width="100%" height="100%">
          <PieChart>
            <Pie
              data={data}
              cx="50%"
              cy="50%"
              innerRadius={50}
              outerRadius={80}
              paddingAngle={2}
              dataKey="value"
              label={({ name, percent }) => `${name} ${((percent || 0) * 100).toFixed(0)}%`}
            >
              {data.map((entry, index) => (
                <Cell key={`cell-${index}`} fill={entry.color} />
              ))}
            </Pie>
            <Tooltip 
              formatter={(value) => formatExactCurrency(Number(value), currency)}
              contentStyle={{ 
                backgroundColor: 'hsl(var(--card))', 
                border: '1px solid hsl(var(--border))' 
              }}
            />
          </PieChart>
        </ResponsiveContainer>}
      </CardContent>
    </Card>
  );
}

function CashFlowChart({ data, currency, consolidated = false }: { data: CashFlowData[]; currency: string; consolidated?: boolean }) {
  return (
    <Card className="bg-card/50 border-border/50">
      <CardHeader>
        <CardTitle className="text-base">Flux de trésorerie</CardTitle>
        <CardDescription>{consolidated ? `Flux bruts en ${currency}, transferts internes inclus` : `Entrées et sorties du compte sélectionné en ${currency}`}</CardDescription>
      </CardHeader>
      <CardContent className="h-64">
        {data.length === 0 ? <p>Aucune opération terminée pour ce compte.</p> :
        <ResponsiveContainer width="100%" height="100%">
          <BarChart data={data}>
            <CartesianGrid strokeDasharray="3 3" stroke="hsl(var(--border))" />
            <XAxis 
              dataKey="month" 
              tick={{ fontSize: 10 }} 
              stroke="hsl(var(--muted-foreground))" 
            />
            <YAxis 
              tick={{ fontSize: 10 }} 
              stroke="hsl(var(--muted-foreground))"
              tickFormatter={formatCompactCurrency}
            />
            <Tooltip 
              formatter={(value) => formatExactCurrency(Number(value), currency)}
              contentStyle={{ 
                backgroundColor: 'hsl(var(--card))', 
                border: '1px solid hsl(var(--border))' 
              }}
            />
            <Legend />
            <Bar dataKey="inflows" fill="#10b981" name="Entrées" radius={[4, 4, 0, 0]} />
            <Bar dataKey="outflows" fill="#ef4444" name="Sorties" radius={[4, 4, 0, 0]} />
          </BarChart>
        </ResponsiveContainer>}
      </CardContent>
    </Card>
  );
}

function TreasuryTrendChart({ data, currency, consolidated = false }: { data: TrendData[]; currency: string; consolidated?: boolean }) {
  return (
    <Card className="bg-card/50 border-border/50">
      <CardHeader>
        <CardTitle className="text-base">Évolution de la trésorerie</CardTitle>
        <CardDescription>{consolidated ? `Soldes mensuels reconstitués en ${currency}` : `Solde après la dernière opération mensuelle du compte sélectionné en ${currency}`}</CardDescription>
      </CardHeader>
      <CardContent className="h-64">
        {data.length === 0 ? <p>Aucun solde historique fiable pour ce compte.</p> :
        <ResponsiveContainer width="100%" height="100%">
          <AreaChart data={data}>
            <CartesianGrid strokeDasharray="3 3" stroke="hsl(var(--border))" />
            <XAxis 
              dataKey="month" 
              tick={{ fontSize: 10 }} 
              stroke="hsl(var(--muted-foreground))" 
            />
            <YAxis 
              tick={{ fontSize: 10 }} 
              stroke="hsl(var(--muted-foreground))"
              tickFormatter={formatCompactCurrency}
            />
            <Tooltip 
              formatter={(value) => formatExactCurrency(Number(value), currency)}
              contentStyle={{ 
                backgroundColor: 'hsl(var(--card))', 
                border: '1px solid hsl(var(--border))' 
              }}
            />
            <Area
              type="monotone"
              dataKey="balance"
              fill="#3b82f6"
              fillOpacity={0.3}
              stroke="#3b82f6"
              strokeWidth={2}
              name="Solde"
            />
          </AreaChart>
        </ResponsiveContainer>}
      </CardContent>
    </Card>
  );
}

function TreasurySkeleton() {
  return (
    <div className="space-y-6">
      <div className="grid grid-cols-1 md:grid-cols-3 gap-4">
        <Skeleton className="h-28" />
        <Skeleton className="h-28" />
        <Skeleton className="h-28" />
      </div>
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
        <Skeleton className="h-72" />
        <Skeleton className="h-72" />
      </div>
      <Skeleton className="h-72" />
    </div>
  );
}

// =====================================================
// REVOLUT SYNC PANEL
// =====================================================

function RevolutSyncPanel() {
  const { data: connection, isLoading: connectionLoading } = useRevolutConnection();
  const { syncData } = useRevolutSync();

  const handleSync = () => {
    toast.info("Synchronisation en cours...");
    syncData.mutate(undefined, {
      onSuccess: (data) => {
        if (data.balance_warnings.length > 0) {
          toast.warning("Soldes Revolut à vérifier", {
            description: formatBalanceWarnings(data.balance_warnings),
          });
        } else {
          toast.success("Synchronisation réussie", {
            description: `${data.accounts_synced} comptes et ${data.transactions_synced} transactions synchronisés`,
          });
        }
      },
      onError: (error) => {
        toast.error("Erreur de synchronisation", {
          description: error.message || "Impossible de synchroniser les données Revolut",
        });
      },
    });
  };

  const isConnected = connection?.isConnected ?? false;
  const lastSyncAt = connection?.lastSyncAt;

  return (
    <Card className="bg-card/50 border-border/50">
      <CardHeader className="pb-3">
        <div className="flex items-center justify-between">
          <div className="flex items-center gap-3">
            <Landmark className="h-5 w-5" aria-label="Revolut" />
            <div>
              <CardTitle className="text-base">Synchronisation Revolut</CardTitle>
              <CardDescription>
                {connectionLoading ? "Vérification de la connexion..." :
                  lastSyncAt
                    ? `Dernière synchronisation réussie le ${format(new Date(lastSyncAt), "PPP 'à' HH:mm", { locale: fr })}`
                    : "Aucune synchronisation réussie (clé API Revolut)"}
              </CardDescription>
            </div>
          </div>
          <div className="flex items-center gap-2">
            {connectionLoading ? (
              <Badge variant="outline" className="flex items-center gap-1">
                <Loader2 className="h-3 w-3 animate-spin" />
                Chargement...
              </Badge>
            ) : isConnected ? (
              <Badge variant="default" className="flex items-center gap-1 bg-emerald-500">
                <CheckCircle className="h-3 w-3" />
                Connecté
              </Badge>
            ) : (
              <Badge variant="destructive" className="flex items-center gap-1">
                <XCircle className="h-3 w-3" />
                Non connecté
              </Badge>
            )}
          </div>
        </div>
      </CardHeader>
      <CardContent>
        <div className="flex items-center gap-2">
          <Button
            onClick={handleSync}
            disabled={syncData.isPending}
            variant="default"
          >
            {syncData.isPending ? (
              <Loader2 className="h-4 w-4 mr-2 animate-spin" />
            ) : (
              <RefreshCw className="h-4 w-4 mr-2" />
            )}
            Synchroniser
          </Button>
        </div>
      </CardContent>
    </Card>
  );
}

// =====================================================
// MAIN COMPONENT
// =====================================================

function ConsolidatedTreasury({ accounts, transactions, currency }: {
  accounts: OrusRevolutAccount[];
  transactions: OrusRevolutTransaction[];
  currency: string;
}) {
  const today = new Date().toISOString().slice(0, 10);
  const ends = useMemo(() => monthEnds(today), [today]);
  const accountIds = useMemo(() => new Set(accounts.map((account) => account.revolut_account_id)), [accounts]);
  const completed = useMemo(() => transactions.filter((tx) =>
    accountIds.has(tx.revolut_account_id) && tx.state === "completed" && tx.completed_at
      && tx.completed_at.slice(0, 10) >= `${ends[0].slice(0, 7)}-01`
      && tx.completed_at.slice(0, 10) <= today,
  ), [transactions, accountIds, ends, today]);
  const reliableHistory = useMemo(() => balancesMatchHistory(accounts, transactions), [accounts, transactions]);
  const requests = useMemo(() => {
    const needed = accounts.filter((account) => Number(account.balance) !== 0)
      .map((account) => ({ currency: account.currency, date: today }));
    for (const tx of completed) {
      if (Number(tx.amount) !== 0) needed.push({ currency: tx.currency, date: tx.completed_at!.slice(0, 10) });
    }
    if (reliableHistory) {
      for (const date of ends) {
        for (const balance of historicalBalances(accounts, transactions, date)) {
          if (balance.amount !== 0) needed.push({ currency: balance.currency, date });
        }
      }
    }
    return needed;
  }, [accounts, completed, ends, reliableHistory, today, transactions]);
  const rates = useQuery({
    queryKey: ["orus", "treasury-reference-rates", currency, requests],
    queryFn: () => fetchReferenceRates(requests, currency, async (from, to, date) => {
      const { data, error } = await orusReferenceRates.rpc("orus_reference_rate", {
        p_from: from, p_to: to, p_date: date,
      });
      if (error) throw error;
      return data[0] ?? null;
    }),
    enabled: accounts.length > 0,
    staleTime: 5 * 60 * 1000,
  });

  const analysis = useMemo(() => {
    if (!rates.data) return null;
    const balances = accounts.map((account) => ({ currency: account.currency, amount: Number(account.balance) }));
    const balancesValid = accounts.every((account) => account.balance !== null && Number.isFinite(Number(account.balance)));
    let total = balancesValid ? convertAmounts(balances, today, currency, rates.data) : null;
    const byCurrency = new Map<string, number>();
    for (const balance of balances) {
      const value = convertAmounts([balance], today, currency, rates.data);
      if (value === null) {
        total = null;
        continue;
      }
      byCurrency.set(balance.currency, (byCurrency.get(balance.currency) ?? 0) + value);
    }
    const monthly = new Map<string, { inflows: number; outflows: number }>();
    let missingFlowRate = false;
    for (const tx of completed) {
      const date = tx.completed_at!.slice(0, 10);
      if (tx.amount === null) {
        missingFlowRate = true;
        continue;
      }
      const value = convertAmounts([{ currency: tx.currency, amount: Number(tx.amount) }], date, currency, rates.data);
      if (value === null) {
        missingFlowRate = true;
        continue;
      }
      const month = date.slice(0, 7);
      const sums = monthly.get(month) ?? { inflows: 0, outflows: 0 };
      if (value >= 0) sums.inflows += value;
      else sums.outflows -= value;
      monthly.set(month, sums);
    }
    const flows = missingFlowRate ? null : [...monthly.entries()].sort(([a], [b]) => a.localeCompare(b))
      .map(([month, values]) => ({ month, ...values, net: values.inflows - values.outflows }));
    let trend: TrendData[] | null = null;
    if (reliableHistory) {
      const points = ends.map((date) => ({
        month: date.slice(0, 7),
        balance: convertAmounts(historicalBalances(accounts, transactions, date), date, currency, rates.data),
      }));
      if (points.every((point) => point.balance !== null)) {
        trend = points.map((point) => ({ month: point.month, balance: point.balance! }));
      }
    }
    return {
      total,
      distribution: total === null ? null : [...byCurrency.entries()].map(([name, balance]) => ({ name, balance })),
      flows,
      trend,
    };
  }, [accounts, completed, currency, ends, rates.data, reliableHistory, today, transactions]);

  if (!accounts.length) return null;
  return <section className="space-y-4">
    <div>
      <h3 className="text-lg font-semibold">Analyse consolidée ({currency})</h3>
      <p className="text-sm text-muted-foreground">
        Comptes actifs en devises uniquement. Cours de référence journaliers, jusqu'à sept jours avant la date considérée.
      </p>
    </div>
    {rates.isLoading ? <Skeleton className="h-28" /> : rates.isError ? (
      <p role="alert">Impossible de charger les cours de change pour l'analyse consolidée.</p>
    ) : analysis && <>
      {analysis.total === null ? <p role="alert">Solde consolidé indisponible : un solde ou un cours de change manque.</p> :
      <Card className="bg-card/50 border-border/50">
        <CardHeader>
          <CardDescription>Soldes synchronisés, valorisés au {today}</CardDescription>
          <CardTitle><AmountDisplay value={analysis.total} currency={currency} /></CardTitle>
        </CardHeader>
      </Card>}
      <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
        {analysis.distribution && <CurrencyDistributionChart balances={analysis.distribution} currency={currency} consolidated />}
        {analysis.flows === null
          ? <p role="alert">Flux consolidés indisponibles : un montant ou un cours historique manque.</p>
          : <CashFlowChart data={analysis.flows} currency={currency} consolidated />}
      </div>
      {analysis.trend === null
        ? <p className="text-sm text-muted-foreground">{reliableHistory
          ? "Historique consolidé indisponible : un cours historique manque."
          : "Historique consolidé indisponible : les soldes bancaires ne correspondent pas à l'historique des opérations."}</p>
        : <TreasuryTrendChart data={analysis.trend} currency={currency} consolidated />}
    </>}
  </section>;
}

export function AccountingTreasuryView() {
  const { data: revolutAccounts, isLoading: accountsLoading, error: accountsError } = useOrusRevolutAccounts();
  const { data: transactions, isLoading: txLoading, error: txError } = useOrusRevolutTransactions();
  const [selectedAccountId, setSelectedAccountId] = useState("");
  const { settings, isLoading: settingsLoading, isError: settingsError } = useSettingsContext();

  const isLoading = accountsLoading || txLoading;
  const error = accountsError || txError;
  const fiatAccounts = useMemo(() => (revolutAccounts ?? []).filter(
    (account) => account.state === "active" && FIAT_CURRENCIES.has(account.currency),
  ), [revolutAccounts]);
  const otherAccounts = useMemo(() => (revolutAccounts ?? []).filter(
    (account) => account.state === "active" && !FIAT_CURRENCIES.has(account.currency) && Number(account.balance) !== 0,
  ), [revolutAccounts]);
  const selectedAccount = fiatAccounts.find((account) => account.revolut_account_id === selectedAccountId)
    ?? fiatAccounts.find((account) => account.currency === "EUR")
    ?? fiatAccounts[0];
  const selectedTransactions = useMemo(() => (transactions ?? []).filter(
    (transaction) => transaction.revolut_account_id === selectedAccount?.revolut_account_id
      && transaction.currency === selectedAccount?.currency
      && transaction.completed_at && transaction.state?.toLowerCase() === "completed",
  ), [transactions, selectedAccount]);

  const currencyBalances = useMemo<CurrencyBalance[]>(() => {
    const balancesByCurrency: Record<string, number> = {};
    fiatAccounts.forEach((account) => {
      balancesByCurrency[account.currency] = (balancesByCurrency[account.currency] || 0) + Number(account.balance);
    });
    return Object.entries(balancesByCurrency)
      .map(([currency, balance]) => ({ currency, balance }))
      .sort((a, b) => a.currency.localeCompare(b.currency));
  }, [fiatAccounts]);

  // Calculate cash flow data from transactions
  const cashFlowData = useMemo<CashFlowData[]>(() => {
    if (!selectedTransactions.length) {
      return [];
    }

    // Group transactions by month
    const monthlyData: Record<string, { inflows: number; outflows: number }> = {};
    selectedTransactions
      .forEach((tx) => {
        const date = new Date(tx.completed_at!);
        const monthKey = `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}`;
        
        if (!monthlyData[monthKey]) {
          monthlyData[monthKey] = { inflows: 0, outflows: 0 };
        }
        
        const amount = Number(tx.amount);
        if (amount > 0) {
          monthlyData[monthKey].inflows += amount;
        } else {
          monthlyData[monthKey].outflows += Math.abs(amount);
        }
      });

    const monthNames = ["Jan", "Fév", "Mar", "Avr", "Mai", "Juin", "Juil", "Août", "Sep", "Oct", "Nov", "Déc"];

    return Object.entries(monthlyData)
      .sort((a, b) => a[0].localeCompare(b[0]))
      .slice(-6)
      .map(([key, data]) => {
        const [, month] = key.split("-");
        return {
          month: `${monthNames[parseInt(month) - 1]} ${key.slice(0, 4)}`,
          inflows: data.inflows,
          outflows: data.outflows,
          net: data.inflows - data.outflows,
        };
      });
  }, [selectedTransactions]);

  // Calculate trend data from transactions
  const trendData = useMemo<TrendData[]>(() => {
    if (!selectedTransactions.length) {
      return [];
    }

    // Calculate cumulative balance by month
    const sortedTx = [...selectedTransactions]
      .sort((a, b) => new Date(a.completed_at!).getTime() - new Date(b.completed_at!).getTime());

    const monthlyBalances: Record<string, { timestamp: string; balance: number | null; ambiguous: boolean }> = {};
    sortedTx.forEach((tx) => {
      const date = new Date(tx.completed_at!);
      const monthKey = `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}`;
      const timestamp = date.toISOString();
      const balance = tx.balance_after === null ? null : Number(tx.balance_after);
      const previous = monthlyBalances[monthKey];
      monthlyBalances[monthKey] = {
        timestamp,
        balance,
        ambiguous: previous?.timestamp === timestamp
          && (previous.ambiguous || previous.balance !== balance),
      };
    });

    const monthNames = ["Jan", "Fév", "Mar", "Avr", "Mai", "Juin", "Juil", "Août", "Sep", "Oct", "Nov", "Déc"];

    return Object.entries(monthlyBalances)
      .sort((a, b) => a[0].localeCompare(b[0]))
      .slice(-12)
      .filter(([, value]) => value.balance !== null && !value.ambiguous)
      .map(([key, value]) => {
        const [, month] = key.split("-");
        return {
          month: `${monthNames[parseInt(month) - 1]} ${key.slice(0, 4)}`,
          balance: value.balance!,
        };
      });
  }, [selectedTransactions]);

  // Get last sync time
  const lastSynced = useMemo(() => {
    if (!revolutAccounts?.length) return null;
    const dates = revolutAccounts
      .filter(a => a.last_synced_at)
      .map(a => new Date(a.last_synced_at!));
    if (!dates.length) return null;
    return format(Math.max(...dates.map(d => d.getTime())), "dd MMM yyyy HH:mm", { locale: fr });
  }, [revolutAccounts]);

  if (isLoading) {
    return <TreasurySkeleton />;
  }

  if (error) {
    return (
      <Card className="bg-card/50 border-border/50">
        <CardContent className="py-16 text-center">
          <Wallet className="h-12 w-12 mx-auto text-muted-foreground mb-4" />
          <p className="text-muted-foreground">Erreur lors du chargement des données</p>
        </CardContent>
      </Card>
    );
  }

  return (
    <div className="space-y-6">
      {/* Summary header */}
      <div className="flex items-center justify-between">
        <div>
          <h2 className="text-xl font-bold">Trésorerie</h2>
          <p className="text-muted-foreground text-sm">
            Soldes affichés par devise ; total multidevise non calculé.
          </p>
        </div>
        <div className="flex items-center gap-4">
          {lastSynced && (
            <div className="flex items-center gap-1 text-xs text-muted-foreground">
              <RefreshCw className="h-3 w-3" />
              {lastSynced}
            </div>
          )}
        </div>
      </div>

      {/* Currency balance cards */}
      <div className="grid grid-cols-1 md:grid-cols-3 gap-4">
        {currencyBalances.map((balance) => (
          <CurrencyBalanceCard key={balance.currency} balance={balance} />
        ))}
      </div>

      {/* Revolut Sync Panel */}
      <RevolutSyncPanel />

      {settingsLoading ? <Skeleton className="h-28" /> : settingsError || !settings?.baseCurrency
        ? <p role="alert">Devise de l'application indisponible pour l'analyse consolidée.</p>
        : <ConsolidatedTreasury accounts={fiatAccounts} transactions={transactions ?? []} currency={settings.baseCurrency} />}

      {selectedAccount && <>
        <div className="flex items-center gap-3">
          <label htmlFor="treasury-account">Analyse par compte</label>
          <select id="treasury-account" value={selectedAccount.revolut_account_id}
            onChange={(event) => setSelectedAccountId(event.target.value)}
            className="rounded-md border bg-background px-3 py-2 text-sm">
            {fiatAccounts.map((account) => (
              <option key={account.revolut_account_id} value={account.revolut_account_id}>
                {account.name} ({account.currency})
              </option>
            ))}
          </select>
        </div>
        <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
          <CurrencyDistributionChart currency={selectedAccount.currency} balances={fiatAccounts
            .filter((account) => account.currency === selectedAccount.currency)
            .map((account) => ({ name: account.name, balance: Number(account.balance) }))} />
          <CashFlowChart data={cashFlowData} currency={selectedAccount.currency} />
        </div>
        <TreasuryTrendChart data={trendData} currency={selectedAccount.currency} />
      </>}

      {otherAccounts.length > 0 && <Card className="bg-card/50 border-border/50">
        <CardHeader>
          <CardTitle className="text-base">Crypto et autres actifs Revolut</CardTitle>
          <CardDescription>Non inclus dans les soldes par devise ; valorisation en euros non affichée ici.</CardDescription>
        </CardHeader>
        <CardContent>
          {otherAccounts.map((account) => <p key={account.revolut_account_id}>
            {account.currency} : {Number(account.balance).toLocaleString("fr-FR", { maximumFractionDigits: 8 })}
          </p>)}
        </CardContent>
      </Card>}
    </div>
  );
}
