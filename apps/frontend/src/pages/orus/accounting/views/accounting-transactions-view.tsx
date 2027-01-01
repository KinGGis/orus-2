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

import { useDcaQuery, useOrusRevolutAccounts, useOrusRevolutTransactions } from "@/features/orus-integration";
import { ActionButton, CHARGE_FIELDS, FLOW_FIELDS, PAYMENT_FIELDS } from "@/pages/orus/shareholder/views/shareholder-dca-view";

interface BankAllocation {
  id: string;
  transaction_id: string;
  kind: string;
  amount: number;
  amount_gbp: number;
  actor: string;
  created_at: string;
  charge_id: string | null;
  flow_id: string | null;
  payment_id: string | null;
  reason: string | null;
  reverses_id: string | null;
  active: boolean;
  can_reverse: boolean;
}

const sourceFields = new Set(["transactionId", "currency", "valueDate", "chargeDate", "flowDate", "period"]);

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
  const allocations = useDcaQuery<BankAllocation[]>("list_bank_allocations");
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
          t.merchant_name?.toLowerCase().includes(query) ||
          t.revolut_transaction_id.toLowerCase().includes(query)),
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

  if (allocations.error) {
    return (
      <div className="text-destructive py-8">
        Impossible de charger les rapprochements : {(allocations.error as Error).message}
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
          {isLoading || allocations.isLoading ? (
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
                    <TableHead>Historique</TableHead>
                    <TableHead>Rapprochement</TableHead>
                    <TableHead className="text-right">Montant</TableHead>
                    <TableHead className="text-right">Solde après</TableHead>
                    <TableHead>Actions</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {filtered.map((t) => {
                    const events = (allocations.data ?? []).filter((entry) => entry.transaction_id === t.id);
                    const assigned = events.filter((entry) => entry.active).reduce((sum, entry) => sum + Number(entry.amount), 0);
                    const fixed = { transactionId: t.id, currency: t.currency };
                    const initial = { amount: Math.abs(Number(t.amount)) };
                    return (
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
                      <TableCell>
                        {t.revolut_leg_id === null && <Badge variant="destructive">À vérifier</Badge>}
                      </TableCell>
                      <TableCell>
                        {events.length > 0 ? (
                          <details>
                            <summary className="cursor-pointer whitespace-nowrap">
                              {assigned.toLocaleString("fr-FR", { maximumFractionDigits: 2 })} / {Math.abs(Number(t.amount)).toLocaleString("fr-FR", { maximumFractionDigits: 2 })} {t.currency}
                            </summary>
                            {events.map((entry) => (
                              <div key={entry.id} className="text-muted-foreground text-xs">
                                {entry.active ? "Actif" : "Annulé"} · {entry.kind} · {entry.amount} {t.currency} · £{entry.amount_gbp}
                                {" · "}{entry.charge_id ?? entry.flow_id ?? entry.payment_id} · {entry.actor} · {dayString(entry.created_at)}
                                {entry.reason && <> · {entry.reason}</>}
                                {entry.active && entry.can_reverse && (
                                  <ActionButton label="Annuler" title="Annuler cette affectation"
                                    description="La correction est conservée dans le journal ; une opération créée depuis cette transaction doit rester entièrement affectée."
                                    action="reverse_bank_entry" fixed={{ eventId: entry.id }}
                                    fields={[{ name: "reason", label: "Motif de correction", type: "textarea", required: true }]} />
                                )}
                                {entry.active && (
                                  <ActionButton label="Corriger" title="Changer la transaction rapprochée"
                                    description="La nouvelle transaction doit avoir la même date et la même devise. L'annulation et le remplacement sont conservés dans le journal."
                                    action="replace_bank_entry" fixed={{ eventId: entry.id }}
                                    fields={[
                                      { name: "transactionId", label: "Nouvelle transaction", type: "transaction", required: true },
                                      { name: "reason", label: "Motif de correction", type: "textarea", required: true },
                                    ]} />
                                )}
                              </div>
                            ))}
                          </details>
                        ) : <span className="text-muted-foreground">Non affectée</span>}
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
                      <TableCell className="space-x-1 whitespace-nowrap">
                        {t.state === "completed" && t.revolut_leg_id != null && (
                          <>
                            {Number(t.amount) < 0 && (
                              <ActionButton label="Charge" title="Créer une charge depuis la transaction"
                                action="record_charge" fixed={fixed} initial={initial}
                                fields={CHARGE_FIELDS.filter((field) => !sourceFields.has(field.name))} />
                            )}
                            <ActionButton label="Flux interne" title="Créer un flux depuis la transaction"
                              action="record_internal_flow" fixed={fixed} initial={initial}
                              fields={FLOW_FIELDS.filter((field) => !sourceFields.has(field.name))} />
                            {Number(t.amount) > 0 && (
                              <>
                                <ActionButton label="Paiement DCA" title="Enregistrer un paiement depuis la transaction"
                                  action="record_payment" fixed={fixed} initial={initial}
                                  fields={PAYMENT_FIELDS.filter((field) => !sourceFields.has(field.name))} />
                                <ActionButton label="Remboursement" title="Rapprocher un remboursement"
                                  action="match_bank_entry" fixed={{ ...fixed, kind: "charge_reimbursement" }} initial={initial}
                                  fields={[
                                    { name: "targetId", label: "Créance", type: "charge", required: true },
                                    { name: "amount", label: "Montant affecté", type: "number", required: true },
                                    { name: "amountGbp", label: "Montant GBP", type: "number" },
                                    { name: "fxRate", label: "Taux vers GBP", type: "number" },
                                  ]} />
                              </>
                            )}
                          </>
                        )}
                      </TableCell>
                    </TableRow>
                    );
                  })}
                </TableBody>
              </Table>
            </div>
          )}
        </CardContent>
      </Card>
    </div>
  );
}

function dayString(value: string) {
  return value.slice(0, 10);
}

export default AccountingTransactionsView;
