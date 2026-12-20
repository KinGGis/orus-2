/**
 * AccountingTransactionsView - Revolut bank transaction history tab
 */
import { useMemo, useState } from "react";
import { Card, CardContent, CardHeader, CardTitle, CardDescription } from "@wealthfolio/ui/components/ui/card";
import { Badge } from "@wealthfolio/ui/components/ui/badge";
import { Input } from "@wealthfolio/ui/components/ui/input";
import { Skeleton } from "@wealthfolio/ui/components/ui/skeleton";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@wealthfolio/ui/components/ui/select";
import { EmptyPlaceholder, AmountDisplay } from "@wealthfolio/ui";
import { Icons } from "@wealthfolio/ui/components/ui/icons";
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@wealthfolio/ui/components/ui/table";
import { format } from "date-fns";
import { fr } from "date-fns/locale";
import { Search } from "lucide-react";

import { useOrusRevolutAccounts, useOrusRevolutTransactions } from "@/features/orus-integration";

const TYPE_LABELS: Record<string, string> = {
  card_payment: "Paiement carte",
  charge: "Prélèvement",
  exchange: "Change",
  fee: "Frais",
  refund: "Remboursement",
  topup: "Approvisionnement",
  transfer: "Virement",
};

export function AccountingTransactionsView() {
  const { data: transactions, isLoading, error } = useOrusRevolutTransactions();
  const { data: accounts } = useOrusRevolutAccounts();
  const [searchQuery, setSearchQuery] = useState("");
  const [accountFilter, setAccountFilter] = useState("all");
  const [typeFilter, setTypeFilter] = useState("all");

  // Transactions reference the account by its Revolut id
  const accountNames = useMemo(
    () => new Map((accounts ?? []).map((a) => [a.revolut_account_id, `${a.name} (${a.currency})`])),
    [accounts],
  );

  const types = useMemo(
    () => Array.from(new Set((transactions ?? []).map((t) => t.type))).sort(),
    [transactions],
  );

  const filtered = useMemo(() => {
    const query = searchQuery.toLowerCase();
    return (transactions ?? []).filter(
      (t) =>
        (accountFilter === "all" || t.revolut_account_id === accountFilter) &&
        (typeFilter === "all" || t.type === typeFilter) &&
        (!query ||
          t.description?.toLowerCase().includes(query) ||
          t.merchant_name?.toLowerCase().includes(query)),
    );
  }, [transactions, searchQuery, accountFilter, typeFilter]);

  if (error) {
    return (
      <div className="flex items-center justify-center py-16">
        <EmptyPlaceholder
          icon={<Icons.AlertCircle className="text-destructive h-10 w-10" />}
          title="Erreur de chargement"
          description={(error as Error).message}
        />
      </div>
    );
  }

  if (!isLoading && !transactions?.length) {
    return (
      <div className="flex items-center justify-center py-16">
        <EmptyPlaceholder
          icon={<Icons.Receipt className="text-muted-foreground h-10 w-10" />}
          title="Aucune transaction"
          description="Aucune transaction bancaire synchronisée."
        />
      </div>
    );
  }

  return (
    <div className="space-y-4">
      <Card className="p-3">
        <div className="flex flex-col gap-3 sm:flex-row sm:items-center">
          <div className="relative max-w-sm flex-1">
            <Search className="text-muted-foreground absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2" />
            <Input
              placeholder="Rechercher..."
              value={searchQuery}
              onChange={(e) => setSearchQuery(e.target.value)}
              className="pl-9"
            />
          </div>
          <Select value={accountFilter} onValueChange={setAccountFilter}>
            <SelectTrigger className="sm:w-56">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">Tous les comptes</SelectItem>
              {(accounts ?? []).map((a) => (
                <SelectItem key={a.id} value={a.revolut_account_id}>
                  {a.name} ({a.currency})
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <Select value={typeFilter} onValueChange={setTypeFilter}>
            <SelectTrigger className="sm:w-48">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">Tous les types</SelectItem>
              {types.map((type) => (
                <SelectItem key={type} value={type}>
                  {TYPE_LABELS[type] ?? type}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
        </div>
      </Card>

      <Card>
        <CardHeader className="pb-3">
          <CardTitle className="text-base">Historique des transactions</CardTitle>
          <CardDescription>
            {filtered.length} transaction{filtered.length > 1 ? "s" : ""} Revolut
          </CardDescription>
        </CardHeader>
        <CardContent className="p-0">
          {isLoading ? (
            <div className="space-y-2 p-4">
              {[1, 2, 3, 4, 5].map((i) => (
                <Skeleton key={i} className="h-12 w-full" />
              ))}
            </div>
          ) : (
            <div className="overflow-x-auto">
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>Date</TableHead>
                    <TableHead>Compte</TableHead>
                    <TableHead>Type</TableHead>
                    <TableHead>Description</TableHead>
                    <TableHead className="text-right">Montant</TableHead>
                    <TableHead className="text-right">Solde après</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {filtered.map((t) => (
                    <TableRow key={t.id}>
                      <TableCell className="whitespace-nowrap font-medium">
                        {t.completed_at
                          ? format(new Date(t.completed_at), "dd MMM yyyy HH:mm", { locale: fr })
                          : "-"}
                      </TableCell>
                      <TableCell className="whitespace-nowrap">
                        {accountNames.get(t.revolut_account_id) ?? t.currency}
                      </TableCell>
                      <TableCell>
                        <Badge variant="secondary">{TYPE_LABELS[t.type] ?? t.type}</Badge>
                      </TableCell>
                      <TableCell className="max-w-xs truncate">
                        {t.merchant_name || t.description || "-"}
                      </TableCell>
                      <TableCell
                        className={`whitespace-nowrap text-right font-medium ${t.amount < 0 ? "text-red-600" : "text-green-600"}`}
                      >
                        <AmountDisplay value={t.amount} currency={t.currency} />
                      </TableCell>
                      <TableCell className="whitespace-nowrap text-right">
                        {t.balance_after != null ? (
                          <AmountDisplay value={t.balance_after} currency={t.currency} />
                        ) : (
                          "-"
                        )}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
          )}
        </CardContent>
      </Card>
    </div>
  );
}

export default AccountingTransactionsView;
