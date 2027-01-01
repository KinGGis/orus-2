/**
 * ShareholderDcaView - Administration of the DCA programme (DFC-DCA-001 / 002).
 * Every button calls the same server action an AI agent reaches through the dca_* MCP tools.
 */
import { useState, type ReactNode } from "react";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@wealthfolio/ui/components/ui/card";
import { Button } from "@wealthfolio/ui/components/ui/button";
import { Input } from "@wealthfolio/ui/components/ui/input";
import { Label } from "@wealthfolio/ui/components/ui/label";
import { Badge } from "@wealthfolio/ui/components/ui/badge";
import { Textarea } from "@wealthfolio/ui/components/ui/textarea";
import { Skeleton } from "@wealthfolio/ui/components/ui/skeleton";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@wealthfolio/ui/components/ui/tabs";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@wealthfolio/ui/components/ui/table";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@wealthfolio/ui/components/ui/dialog";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@wealthfolio/ui/components/ui/select";
import { useToast } from "@wealthfolio/ui/components/ui/use-toast";

import {
  dcaAction, useDcaMutation, useDcaQuery, useOrusRevolutTransactions, type DcaArgs,
} from "@/features/orus-integration";

// eslint-disable-next-line @typescript-eslint/no-explicit-any
type Row = Record<string, any>;

// ---------------------------------------------------------------------------
// Formatting
// ---------------------------------------------------------------------------

function text(value: unknown): string {
  if (value === null || value === undefined) return "";
  return typeof value === "object"
    ? JSON.stringify(value)
    : String(value as string | number | boolean);
}

function num(value: unknown, digits = 2): string {
  if (value === null || value === undefined || value === "") return "—";
  const n = Number(value);
  return Number.isFinite(n)
    ? n.toLocaleString("fr-FR", { minimumFractionDigits: digits, maximumFractionDigits: digits })
    : text(value);
}

const gbp = (value: unknown) => (value === null || value === undefined ? "—" : `£${num(value)}`);
const month = (value: unknown) => (typeof value === "string" ? value.slice(0, 7) : "—");
const day = (value: unknown) => (typeof value === "string" ? value.slice(0, 10) : "—");

const STATUS_VARIANT: Record<string, "default" | "secondary" | "destructive" | "outline"> = {
  published: "default",
  validated: "secondary",
  draft: "outline",
  cashed: "default",
  expected: "outline",
  unmatched: "destructive",
  rejected: "destructive",
  refunded: "secondary",
  active: "default",
  certified: "secondary",
  prospect: "outline",
  suspended: "destructive",
  exited: "secondary",
  open: "destructive",
  settled: "default",
  blocking: "destructive",
  warning: "secondary",
  info: "outline",
  planned: "outline",
  approved: "secondary",
  execution_in_progress: "secondary",
  completed: "default",
  reversed: "secondary",
  ok: "default",
  violated: "destructive",
  missing: "destructive",
  FILLED: "default",
  PARTIAL: "secondary",
  REJECTED: "destructive",
};

function StatusBadge({ value }: { value: unknown }) {
  if (!value) return <span className="text-muted-foreground">—</span>;
  const label = text(value);
  return <Badge variant={STATUS_VARIANT[label] ?? "outline"}>{label}</Badge>;
}

// ---------------------------------------------------------------------------
// Generic action form
// ---------------------------------------------------------------------------

interface Field {
  name: string;
  label: string;
  type?:
    | "text"
    | "number"
    | "date"
    | "month"
    | "select"
    | "textarea"
    | "checkbox"
    | "shareholder"
    | "transaction"
    | "charge";
  options?: string[];
  required?: boolean;
  direction?: "debit" | "credit";
}

function TransactionSelect({ value, onChange, direction }: {
  value: string; onChange: (v: string) => void; direction?: "debit" | "credit";
}) {
  const { data, isLoading, error } = useOrusRevolutTransactions();
  if (error) return <span className="text-destructive text-sm">Impossible de charger les transactions : {(error as Error).message}</span>;
  return (
    <Select value={value} onValueChange={onChange}>
      <SelectTrigger><SelectValue placeholder={isLoading ? "Chargement…" : "Choisir une transaction"} /></SelectTrigger>
      <SelectContent>
        {(data ?? []).filter((t) => t.state === "completed" && t.revolut_leg_id != null &&
          (direction === "debit" ? Number(t.amount) < 0 : direction === "credit" ? Number(t.amount) > 0 : Number(t.amount) !== 0))
          .map((t) => (
            <SelectItem key={t.id} value={t.id}>
              {day(t.completed_at)} · {t.merchant_name || t.description || t.revolut_transaction_id} · {num(t.amount)} {t.currency}
            </SelectItem>
          ))}
      </SelectContent>
    </Select>
  );
}

function ChargeSelect({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const { data, error } = useDcaQuery<Row[]>("list_charges", { openReceivablesOnly: true });
  if (error) return <span className="text-destructive text-sm">Impossible de charger les créances : {(error as Error).message}</span>;
  return (
    <Select value={value} onValueChange={onChange}>
      <SelectTrigger><SelectValue placeholder="Choisir une créance" /></SelectTrigger>
      <SelectContent>
        {(data ?? []).map((charge) => (
          <SelectItem key={charge.id} value={charge.id}>{charge.label} · reste {gbp(charge.remaining_gbp)}</SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

function ShareholderSelect({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const { data } = useDcaQuery<Row[]>("find_shareholders");
  return (
    <Select value={value} onValueChange={onChange}>
      <SelectTrigger>
        <SelectValue placeholder="Choisir un actionnaire" />
      </SelectTrigger>
      <SelectContent>
        {(data ?? []).map((s) => (
          <SelectItem key={s.userId} value={s.userId}>
            {s.name ?? s.email} {s.dcaStatus ? `· DCA ${s.dcaStatus}` : ""}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  );
}

function toInput(value: unknown, type: Field["type"]): string {
  if (value === null || value === undefined) return "";
  if (type === "date") return text(value).slice(0, 10);
  if (type === "month") return text(value).slice(0, 7);
  return text(value);
}

export function ActionButton({
  label,
  title,
  description,
  action,
  fields,
  initial = {},
  fixed = {},
  variant = "outline",
  confirm,
}: {
  label: ReactNode;
  title: string;
  description?: string;
  action: string;
  fields: Field[];
  initial?: Row;
  fixed?: DcaArgs;
  variant?: "default" | "outline" | "secondary" | "destructive" | "ghost";
  confirm?: string;
}) {
  const [open, setOpen] = useState(false);
  const [values, setValues] = useState<Record<string, string>>({});
  const mutation = useDcaMutation<Row>();
  const { toast } = useToast();
  const bankCreation = ["record_charge", "record_payment", "record_internal_flow"].includes(action);
  const transactions = useOrusRevolutTransactions(undefined, open && bankCreation);
  const transactionId = text(fixed.transactionId || values.transactionId);
  const transaction = transactions.data?.find((item) => item.id === transactionId);
  const referenceRate = useDcaQuery<{ rate: string | null; rateDate: string | null; source: string | null }>(
    "get_bank_reference_rate",
    { transactionId },
    open && bankCreation && !!transactionId,
  );
  const bankDate = transaction?.completed_at?.slice(0, 10) ?? "";
  const effectiveValues = bankCreation ? {
    ...values,
    ...(action === "record_charge" ? {
      label: transaction?.merchant_name || transaction?.description || transaction?.revolut_transaction_id || "",
    } : {}),
    amount: transaction ? String(Math.abs(Number(transaction.amount))) : "",
    currency: transaction?.currency ?? "",
    period: bankDate.slice(0, 7),
    chargeDate: bankDate,
    valueDate: bankDate,
    flowDate: bankDate,
    fxRate: values.fxRate ?? referenceRate.data?.rate ?? "",
  } : values;
  const bankFields = new Set(["amount", "currency", "period", "chargeDate", "valueDate", "flowDate"]);
  if (action === "record_charge") bankFields.add("label");

  const openDialog = () => {
    const initialValues = Object.fromEntries(fields.map((f) => [f.name, toInput(initial[f.name], f.type)]));
    if (bankCreation && !initialValues.fxRate) delete initialValues.fxRate;
    setValues(initialValues);
    setOpen(true);
  };

  const submit = () => {
    if (confirm && !window.confirm(confirm)) return;
    const args: DcaArgs = { ...fixed };
    for (const field of fields) {
      const raw = effectiveValues[field.name]?.trim() ?? "";
      if (raw === "") continue;
      const value =
        field.type === "number"
          ? Number(raw.replace(",", "."))
          : field.type === "checkbox"
            ? raw === "true"
            : raw;
      // "parent.child" fields are sent as a nested object.
      const [parent, child] = field.name.split(".");
      if (child)
        args[parent] = { ...((args[parent] as DcaArgs | undefined) ?? {}), [child]: value };
      else args[field.name] = value;
    }
    mutation.mutate(
      { name: action, args },
      {
        onSuccess: (result) => {
          setOpen(false);
          const warning = result && typeof result === "object" ? (result as Row).warning : null;
          toast({ title: "Enregistré", description: warning ?? undefined });
        },
        onError: (e) =>
          toast({ title: "Refusé", description: (e as Error).message, variant: "destructive" }),
      },
    );
  };

  // One-click action without any field.
  if (fields.length === 0) {
    return (
      <Button size="sm" variant={variant} disabled={mutation.isPending} onClick={submit}>
        {label}
      </Button>
    );
  }

  const set = (name: string) => (v: string) => setValues((prev) => {
    if (name === "transactionId" && v !== prev.transactionId) {
      const next: Record<string, string> = { ...prev, transactionId: v };
      delete next.fxRate;
      delete next.amountGbp;
      return next;
    }
    return { ...prev, [name]: v };
  });

  return (
    <>
      <Button size="sm" variant={variant} onClick={openDialog}>
        {label}
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>{title}</DialogTitle>
            {description && <DialogDescription>{description}</DialogDescription>}
          </DialogHeader>
          <div className="grid gap-3">
            {fields.map((field) => (
              <div key={field.name} className="grid gap-1.5">
                <Label>
                  {field.label}
                  {field.required && " *"}
                </Label>
                {bankCreation && bankFields.has(field.name) ? (
                  <Input
                    type={field.type === "date" || field.type === "month" ? field.type : "text"}
                    value={effectiveValues[field.name] ?? ""}
                    readOnly
                  />
                ) : field.type === "select" || field.type === "checkbox" ? (
                  <Select value={effectiveValues[field.name] ?? ""} onValueChange={set(field.name)}>
                    <SelectTrigger>
                      <SelectValue placeholder="—" />
                    </SelectTrigger>
                    <SelectContent>
                      {(field.type === "checkbox" ? ["true", "false"] : (field.options ?? [])).map(
                        (o) => (
                          <SelectItem key={o} value={o}>
                            {field.type === "checkbox" ? (o === "true" ? "Oui" : "Non") : o}
                          </SelectItem>
                        ),
                      )}
                    </SelectContent>
                  </Select>
                ) : field.type === "shareholder" ? (
                  <ShareholderSelect value={effectiveValues[field.name] ?? ""} onChange={set(field.name)} />
                ) : field.type === "transaction" ? (
                  <TransactionSelect value={effectiveValues[field.name] ?? ""} onChange={set(field.name)} direction={field.direction} />
                ) : field.type === "charge" ? (
                  <ChargeSelect value={effectiveValues[field.name] ?? ""} onChange={set(field.name)} />
                ) : field.type === "textarea" ? (
                  <Textarea
                    value={effectiveValues[field.name] ?? ""}
                    onChange={(e) => set(field.name)(e.target.value)}
                  />
                ) : (
                  <Input
                    type={field.type === "number" ? "text" : (field.type ?? "text")}
                    inputMode={field.type === "number" ? "decimal" : undefined}
                    value={effectiveValues[field.name] ?? ""}
                    onChange={(e) => set(field.name)(e.target.value)}
                  />
                )}
                {bankCreation && field.name === "fxRate" && transactionId && (
                  <span className="text-muted-foreground text-xs">
                    {referenceRate.isLoading ? "Recherche du taux journalier…" :
                      referenceRate.error ? "Taux indisponible : saisissez-le manuellement." :
                        referenceRate.data?.rateDate
                          ? `Taux de référence journalier du ${referenceRate.data.rateDate}, pas le taux d'exécution.`
                          : "Aucun taux récent disponible : saisissez-le manuellement."}
                  </span>
                )}
              </div>
            ))}
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setOpen(false)}>
              Annuler
            </Button>
            <Button
              disabled={
                mutation.isPending || (bankCreation && (!transaction || !bankDate || referenceRate.isLoading)) ||
                fields.some((f) => f.required && !effectiveValues[f.name]?.trim())
              }
              onClick={submit}
            >
              {mutation.isPending ? "…" : "Valider"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

// ---------------------------------------------------------------------------
// Field sets
// ---------------------------------------------------------------------------

const CURRENCIES = ["GBP", "EUR", "USD"];
const PAYMENT_STATUSES = ["expected", "cashed", "unmatched", "rejected", "refunded"];

const SUBSCRIBER_FIELDS: Field[] = [
  { name: "userId", label: "Actionnaire", type: "shareholder", required: true },
  {
    name: "certificationType",
    label: "Certification",
    type: "select",
    options: ["hnw", "sophisticated", "existing_shareholder"],
  },
  { name: "certificationDate", label: "Date de certification", type: "date" },
  { name: "certificationExpiresAt", label: "Expiration de la certification", type: "date" },
  {
    name: "subscriberStatus",
    label: "Statut souscripteur",
    type: "select",
    options: ["prospect", "certified", "active", "suspended", "exited"],
  },
  {
    name: "commitmentStatus",
    label: "Engagement",
    type: "select",
    options: ["active", "suspended", "terminated"],
  },
  { name: "monthlyAmount", label: "Montant mensuel", type: "number" },
  { name: "currency", label: "Devise de l'engagement", type: "select", options: CURRENCIES },
  { name: "paymentCurrency", label: "Devise de paiement", type: "select", options: CURRENCIES },
  { name: "startMonth", label: "Premier mois", type: "month" },
  { name: "endMonth", label: "Dernier mois", type: "month" },
  { name: "entryDate", label: "Date d'entrée", type: "date" },
  { name: "bankReference", label: "Référence bancaire" },
  { name: "notes", label: "Notes", type: "textarea" },
];

export const PAYMENT_FIELDS: Field[] = [
  { name: "transactionId", label: "Transaction reçue", type: "transaction", direction: "credit", required: true },
  { name: "userId", label: "Actionnaire (vide si non identifié)", type: "shareholder" },
  { name: "amount", label: "Montant reçu", type: "number", required: true },
  { name: "currency", label: "Devise", type: "select", options: CURRENCIES },
  { name: "valueDate", label: "Date de valeur (date bancaire par défaut)", type: "date" },
  { name: "fxRate", label: "Taux vers GBP (si non GBP)", type: "number" },
  { name: "amountGbp", label: "Montant GBP (si connu)", type: "number" },
  { name: "bankReference", label: "Référence bancaire" },
  { name: "receivingAccount", label: "Compte de réception" },
  { name: "notes", label: "Notes", type: "textarea" },
];

export const CHARGE_FIELDS: Field[] = [
  { name: "transactionId", label: "Transaction débitée", type: "transaction", direction: "debit", required: true },
  { name: "period", label: "Mois (mois bancaire par défaut)", type: "month" },
  { name: "label", label: "Libellé", required: true },
  { name: "amount", label: "Montant", type: "number", required: true },
  { name: "currency", label: "Devise", type: "select", options: CURRENCIES },
  { name: "fxRate", label: "Taux vers GBP", type: "number" },
  { name: "amountGbp", label: "Montant GBP", type: "number" },
  { name: "allocation", label: "Imputation", type: "select", options: ["fund", "reinvoiced"] },
  { name: "receivableGbp", label: "Créance GBP (refacturée)", type: "number" },
  { name: "chargeDate", label: "Date", type: "date" },
  { name: "category", label: "Catégorie" },
  { name: "counterparty", label: "Contrepartie" },
  { name: "relatedParty", label: "Partie liée", type: "checkbox" },
  { name: "decision", label: "Décision" },
  { name: "notes", label: "Notes", type: "textarea" },
];

export const FLOW_FIELDS: Field[] = [
  { name: "transactionId", label: "Transaction bancaire", type: "transaction", required: true },
  { name: "period", label: "Mois (mois bancaire par défaut)", type: "month" },
  { name: "fromPocket", label: "Compte source (ex. Revolut, Interactive Brokers)", required: true },
  { name: "toPocket", label: "Compte destination", required: true },
  { name: "amount", label: "Montant", type: "number", required: true },
  { name: "currency", label: "Devise", type: "select", options: CURRENCIES },
  { name: "fxRate", label: "Taux vers GBP", type: "number" },
  { name: "amountGbp", label: "Montant GBP", type: "number" },
  { name: "fees", label: "Frais", type: "number" },
  { name: "feesCurrency", label: "Devise des frais", type: "select", options: CURRENCIES },
  { name: "feesFxRate", label: "Taux des frais vers GBP", type: "number" },
  { name: "flowDate", label: "Date", type: "date" },
  { name: "justification", label: "Justification", type: "textarea" },
];

const COMPUTE_FIELDS: Field[] = [
  { name: "method", label: "Méthode", type: "select", options: ["v2_capital", "v1_liability"] },
  { name: "fxEurGbp", label: "Taux EUR→GBP de clôture", type: "number" },
  { name: "fxUsdGbp", label: "Taux USD→GBP de clôture", type: "number" },
  { name: "feesPaidGbp", label: "Frais payés ce mois (GBP)", type: "number" },
  { name: "provisional", label: "Provisoire", type: "checkbox" },
  { name: "anomalyComment", label: "Commentaire d'anomalie", type: "textarea" },
  { name: "documentReference", label: "Référence de l'arrêté" },
];

const PROGRAM_FIELDS: Field[] = [
  { name: "cutoffDay", label: "Jour de cut-off", type: "number" },
  { name: "managementFeePct", label: "Frais de gestion annuels (%)", type: "number" },
  { name: "minMonthlyAmount", label: "Montant mensuel minimum", type: "number" },
  { name: "reconciliationThresholdPct", label: "Seuil de réconciliation (%)", type: "number" },
  { name: "restatementThresholdPct", label: "Seuil de retraitement (%)", type: "number" },
  { name: "receivableThresholdClosings", label: "Créance ouverte max (clôtures)", type: "number" },
  { name: "transferCostThresholdPct", label: "Seuil coût de transfert (%)", type: "number" },
  { name: "annualCostBudgetPct", label: "Budget de coûts annuel (%)", type: "number" },
  { name: "paymentReminderDays", label: "Relance paiement (jours)", type: "number" },
  { name: "lockupYears", label: "Lock-up (années)", type: "number" },
  { name: "conversionRatio", label: "Ratio de conversion", type: "number" },
  { name: "conversionDate", label: "Date de conversion", type: "date" },
  { name: "destinationTicker", label: "Titre de destination (ticker)" },
  { name: "dilutionAlertThresholdPct", label: "Seuil d'alerte de dilution (%)", type: "number" },
  { name: "endMonth", label: "Fin du programme", type: "month" },
  { name: "status", label: "Statut" },
  { name: "notes", label: "Notes", type: "textarea" },
];

const PROGRAM_KEYS: Record<string, string> = {
  cutoffDay: "cutoff_day",
  managementFeePct: "management_fee_pct",
  minMonthlyAmount: "min_monthly_amount",
  reconciliationThresholdPct: "reconciliation_threshold_pct",
  restatementThresholdPct: "restatement_threshold_pct",
  receivableThresholdClosings: "receivable_threshold_closings",
  transferCostThresholdPct: "transfer_cost_threshold_pct",
  annualCostBudgetPct: "annual_cost_budget_pct",
  paymentReminderDays: "payment_reminder_days",
  lockupYears: "lockup_years",
  conversionRatio: "conversion_ratio",
  conversionDate: "conversion_date",
  destinationTicker: "destination_ticker",
  dilutionAlertThresholdPct: "dilution_alert_threshold_pct",
  endMonth: "end_month",
  status: "status",
  notes: "notes",
};

// ---------------------------------------------------------------------------
// Building blocks
// ---------------------------------------------------------------------------

function Section({
  title,
  description,
  actions,
  children,
}: {
  title: string;
  description?: string;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <Card>
      <CardHeader className="flex flex-row items-start justify-between gap-3 space-y-0">
        <div>
          <CardTitle className="text-base">{title}</CardTitle>
          {description && <CardDescription>{description}</CardDescription>}
        </div>
        {actions && <div className="flex flex-wrap gap-2">{actions}</div>}
      </CardHeader>
      <CardContent className="overflow-x-auto">{children}</CardContent>
    </Card>
  );
}

function Loading({
  error,
  loading,
  children,
}: {
  error: unknown;
  loading: boolean;
  children: ReactNode;
}) {
  if (loading) return <Skeleton className="h-32 w-full" />;
  if (error) return <p className="text-destructive text-sm">{(error as Error).message}</p>;
  return <>{children}</>;
}

function Empty({ cols, text = "Aucune donnée" }: { cols: number; text?: string }) {
  return (
    <TableRow>
      <TableCell colSpan={cols} className="text-muted-foreground text-center">
        {text}
      </TableCell>
    </TableRow>
  );
}

function Kpi({ label, value, hint }: { label: string; value: ReactNode; hint?: ReactNode }) {
  return (
    <Card className="p-3">
      <p className="text-muted-foreground text-xs font-medium uppercase tracking-wider">{label}</p>
      <p className="mt-1 text-lg font-semibold">{value}</p>
      {hint && <p className="text-muted-foreground text-xs">{hint}</p>}
    </Card>
  );
}

// ---------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------

function OverviewTab() {
  const overview = useDcaQuery<Row>("get_overview");
  const alerts = useDcaQuery<Row>("get_alerts");
  const o = overview.data ?? {};
  const program: Row = o.program ?? {};
  const programInitial = Object.fromEntries(
    Object.entries(PROGRAM_KEYS).map(([k, col]) => [k, program[col]]),
  );

  return (
    <div className="space-y-4">
      <Loading loading={overview.isLoading} error={overview.error}>
        <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
          <Kpi
            label="Parts financées (DCA)"
            value={num(o.dcaUnits, 6)}
            hint={
              Number(o.unattributedUnits)
                ? `${num(o.unitsOutstanding, 6)} au registre, dont ${num(o.unattributedUnits, 6)} non attribuées`
                : undefined
            }
          />
          <Kpi label="Engagements mensuels actifs" value={gbp(o.activeMonthlyCommitment)} />
          <Kpi
            label="Prochaine clôture"
            value={o.openClosing ? month(o.openClosing.period) : "—"}
            hint={o.openClosing?.status}
          />
          <Kpi
            label="Souscripteurs"
            value={Object.values((o.subscribersByStatus ?? {}) as Record<string, number>).reduce(
              (a, b) => a + b,
              0,
            )}
            hint={Object.entries((o.subscribersByStatus ?? {}) as Record<string, number>)
              .map(([k, v]) => `${v} ${k}`)
              .join(" · ")}
          />
          <Kpi label="Paiements non rapprochés" value={o.unmatchedPayments ?? 0} />
        </div>
      </Loading>

      <Section
        title="Alertes et contrôles"
        description={alerts.data ? `Évaluées le ${day(alerts.data.evaluatedOn)}` : undefined}
        actions={
          <ActionButton
            label="Paramètres du programme"
            title="Paramètres du programme"
            action="update_program"
            fields={PROGRAM_FIELDS}
            initial={programInitial}
          />
        }
      >
        <Loading loading={alerts.isLoading} error={alerts.error}>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Code</TableHead>
                <TableHead>Gravité</TableHead>
                <TableHead>Message</TableHead>
                <TableHead>Référence</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {((alerts.data?.alerts ?? []) as Row[]).length === 0 && (
                <Empty cols={4} text="Aucune alerte" />
              )}
              {((alerts.data?.alerts ?? []) as Row[]).map((a, i) => (
                <TableRow key={`${a.code}-${i}`}>
                  <TableCell className="font-mono">{a.code}</TableCell>
                  <TableCell>
                    <StatusBadge value={a.severity} />
                  </TableCell>
                  <TableCell>{a.message}</TableCell>
                  <TableCell className="text-muted-foreground font-mono text-xs">
                    {a.reference ?? ""}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
          {((alerts.data?.notImplemented ?? []) as string[]).map((n) => (
            <p key={n} className="text-muted-foreground mt-2 text-xs">
              Non couvert : {n}
            </p>
          ))}
        </Loading>
      </Section>
    </div>
  );
}

function SubscribersTab() {
  const subscribers = useDcaQuery<Row[]>("list_subscribers");
  return (
    <Section
      title="Souscripteurs"
      description="Un souscripteur est un actionnaire Orus ; la certification est enregistrée dans sa fiche conformité."
      actions={
        <ActionButton
          label="Ajouter un souscripteur"
          title="Souscripteur DCA"
          action="upsert_subscriber"
          fields={SUBSCRIBER_FIELDS}
          variant="default"
        />
      }
    >
      <Loading loading={subscribers.isLoading} error={subscribers.error}>
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Nom</TableHead>
              <TableHead>Statut</TableHead>
              <TableHead>Engagement</TableHead>
              <TableHead>Certification</TableHead>
              <TableHead className="text-right">Versé (GBP)</TableHead>
              <TableHead className="text-right">Parts</TableHead>
              <TableHead className="text-right">Valeur</TableHead>
              <TableHead />
            </TableRow>
          </TableHeader>
          <TableBody>
            {(subscribers.data ?? []).length === 0 && <Empty cols={8} />}
            {(subscribers.data ?? []).map((s) => (
              <TableRow key={s.id}>
                <TableCell>
                  <div className="font-medium">{s.name ?? "—"}</div>
                  <div className="text-muted-foreground text-xs">{s.email}</div>
                </TableCell>
                <TableCell>
                  <StatusBadge value={s.subscriberStatus} />
                </TableCell>
                <TableCell>
                  {num(s.monthlyAmount)} {s.currency} / mois
                  <div className="text-muted-foreground text-xs">{s.commitmentStatus}</div>
                </TableCell>
                <TableCell>
                  {s.certificationType ?? "—"}
                  <div className="text-muted-foreground text-xs">
                    expire {day(s.certificationExpiresAt)}
                  </div>
                </TableCell>
                <TableCell className="text-right">{gbp(s.paidGbp)}</TableCell>
                <TableCell className="text-right font-mono">{num(s.units, 6)}</TableCell>
                <TableCell className="text-right">{gbp(s.valueGbp)}</TableCell>
                <TableCell className="space-x-1 whitespace-nowrap text-right">
                  <ActionButton
                    label="Modifier"
                    title="Souscripteur DCA"
                    action="upsert_subscriber"
                    fields={SUBSCRIBER_FIELDS}
                    initial={{ ...s, commitmentStatus: s.commitmentStatus }}
                    variant="ghost"
                  />
                  <ActionButton
                    label="Envoi document"
                    title="Journaliser un envoi de document"
                    description="Refusé si la certification n'est pas valide (AL-08)."
                    action="log_distribution"
                    fixed={{ userId: s.userId }}
                    fields={[
                      {
                        name: "documentType",
                        label: "Type de document",
                        type: "select",
                        options: [
                          "term_sheet",
                          "nav_statement",
                          "unit_statement",
                          "subscription_form",
                          "other",
                        ],
                        required: true,
                      },
                      { name: "documentReference", label: "Référence" },
                      { name: "period", label: "Mois", type: "month" },
                      {
                        name: "channel",
                        label: "Canal",
                        type: "select",
                        options: ["email", "portal", "post"],
                      },
                      { name: "notes", label: "Notes", type: "textarea" },
                    ]}
                    variant="ghost"
                  />
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </Loading>
    </Section>
  );
}

function PaymentsTab() {
  const [status, setStatus] = useState<string>("all");
  const payments = useDcaQuery<Row[]>("list_payments", status === "all" ? {} : { status });
  return (
    <Section
      title="Paiements"
      description="Cut-off : un paiement reçu jusqu'au jour de cut-off est du mois (groupe A), après il bascule au mois suivant (groupe B)."
      actions={
        <>
          <Select value={status} onValueChange={setStatus}>
            <SelectTrigger className="h-8 w-36">
              <SelectValue />
            </SelectTrigger>
            <SelectContent>
              <SelectItem value="all">Tous</SelectItem>
              {PAYMENT_STATUSES.map((s) => (
                <SelectItem key={s} value={s}>
                  {s}
                </SelectItem>
              ))}
            </SelectContent>
          </Select>
          <ActionButton
            label="Enregistrer un paiement"
            title="Paiement reçu"
            action="record_payment"
            fields={PAYMENT_FIELDS}
            variant="default"
          />
        </>
      }
    >
      <Loading loading={payments.isLoading} error={payments.error}>
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Date de valeur</TableHead>
              <TableHead>Souscripteur</TableHead>
              <TableHead className="text-right">Montant</TableHead>
              <TableHead className="text-right">GBP</TableHead>
              <TableHead>Clôture</TableHead>
              <TableHead className="text-right">Parts</TableHead>
              <TableHead>Statut</TableHead>
              <TableHead />
            </TableRow>
          </TableHeader>
          <TableBody>
            {(payments.data ?? []).length === 0 && <Empty cols={8} />}
            {(payments.data ?? []).map((p) => (
              <TableRow key={p.id}>
                <TableCell>{day(p.valueDate)}</TableCell>
                <TableCell>
                  {p.name ?? <span className="text-destructive">Non identifié</span>}
                </TableCell>
                <TableCell className="text-right">
                  {num(p.amount)} {p.currency}
                </TableCell>
                <TableCell className="text-right">{gbp(p.amountGbp)}</TableCell>
                <TableCell>
                  {month(p.period)}{" "}
                  {p.cutoffGroup && (
                    <span className="text-muted-foreground text-xs">({p.cutoffGroup})</span>
                  )}
                </TableCell>
                <TableCell className="text-right font-mono">
                  {Number(p.units) ? num(p.units, 6) : "—"}
                </TableCell>
                <TableCell>
                  <StatusBadge value={p.status} />
                  {Number(p.bankAllocated) < Number(p.amount) && (
                    <Badge variant="destructive" className="ml-1">À rapprocher</Badge>
                  )}
                </TableCell>
                <TableCell className="space-x-1 whitespace-nowrap text-right">
                  {Number(p.bankAllocated) < Number(p.amount) && (
                    <ActionButton
                      label="Rapprocher"
                      title="Rapprocher le paiement historique"
                      action="match_bank_entry"
                      fixed={{ kind: "dca_payment", targetId: p.id }}
                      initial={{ amount: Number(p.amount) - Number(p.bankAllocated) }}
                      fields={[
                        { name: "transactionId", label: "Transaction reçue", type: "transaction", direction: "credit", required: true },
                        { name: "amount", label: "Montant affecté", type: "number", required: true },
                        { name: "amountGbp", label: "Montant GBP", type: "number" },
                        { name: "fxRate", label: "Taux vers GBP", type: "number" },
                      ]}
                    />
                  )}
                  {!p.userId && (
                    <ActionButton
                      label="Attribuer"
                      title="Attribuer le paiement"
                      description="Rattache le paiement (et ses parts s'il est déjà publié) à un actionnaire."
                      action="attribute_units"
                      fixed={{ paymentId: p.id }}
                      fields={[
                        {
                          name: "userId",
                          label: "Actionnaire",
                          type: "shareholder",
                          required: true,
                        },
                      ]}
                    />
                  )}
                  {p.closingStatus !== "published" && (
                    <ActionButton
                      label="Modifier"
                      title="Modifier le paiement"
                      action="update_payment"
                      fixed={{ paymentId: p.id }}
                      fields={PAYMENT_FIELDS.filter((field) => ["userId", "bankReference", "notes"].includes(field.name))}
                      initial={p}
                      variant="ghost"
                    />
                  )}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </Loading>
    </Section>
  );
}

function AssetBreakdown({ data }: { data: Row }) {
  const accounts = (data.accounts ?? []) as Row[];
  const bank = ((data.bank ?? []) as Row[]).filter((b) => Number(b.balance) !== 0);
  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>Actif au {day(data.asOf)}</TableHead>
          <TableHead className="text-right">Valeur native</TableHead>
          <TableHead className="text-right">Taux</TableHead>
          <TableHead className="text-right">GBP</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {accounts.map((a) => (
          <TableRow key={a.accountId}>
            <TableCell>
              {a.name}
              {a.missing ? (
                <span className="text-destructive text-xs"> · non valorisé</span>
              ) : (
                a.valuationDate !== data.asOf && (
                  <span className="text-muted-foreground text-xs"> · au {day(a.valuationDate)}</span>
                )
              )}
            </TableCell>
            <TableCell className="text-right">
              {a.value != null ? `${num(a.value)} ${a.currency}` : "—"}
            </TableCell>
            <TableCell className="text-right">{a.fxRate != null ? num(a.fxRate, 4) : "—"}</TableCell>
            <TableCell className="text-right">{gbp(a.valueGbp)}</TableCell>
          </TableRow>
        ))}
        {bank.map((b) => (
          <TableRow key={`${b.name}-${b.currency}`}>
            <TableCell>
              Banque Revolut · {b.name}
              {b.missingRate && <span className="text-destructive text-xs"> · taux manquant</span>}
            </TableCell>
            <TableCell className="text-right">
              {num(b.balance)} {b.currency}
            </TableCell>
            <TableCell className="text-right">{b.fxRate != null ? num(b.fxRate, 4) : "—"}</TableCell>
            <TableCell className="text-right">{gbp(b.valueGbp)}</TableCell>
          </TableRow>
        ))}
        <TableRow>
          <TableCell>Créances ouvertes ({data.receivablesCount ?? 0})</TableCell>
          <TableCell />
          <TableCell />
          <TableCell className="text-right">{gbp(data.receivablesGbp)}</TableCell>
        </TableRow>
        <TableRow className="font-semibold">
          <TableCell>Total des actifs du fonds</TableCell>
          <TableCell />
          <TableCell />
          <TableCell className="text-right">{gbp(data.totalGbp)}</TableCell>
        </TableRow>
      </TableBody>
    </Table>
  );
}

function ClosingDetail({ period }: { period: string }) {
  const [open, setOpen] = useState(false);
  const detail = useDcaQuery<Row>("get_closing", { period }, open);
  const d = detail.data ?? {};
  return (
    <>
      <Button size="sm" variant="ghost" onClick={() => setOpen(true)}>
        Détail
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-3xl">
          <DialogHeader>
            <DialogTitle>Clôture {month(period)}</DialogTitle>
            <DialogDescription>
              {d.closing?.status} · méthode {d.closing?.method ?? "—"}
            </DialogDescription>
          </DialogHeader>
          <Loading loading={detail.isLoading} error={detail.error}>
            {d.assetBreakdown ? (
              <AssetBreakdown data={d.assetBreakdown as Row} />
            ) : (
              <p className="text-muted-foreground text-sm">
                Clôture antérieure au calcul sur les actifs du fonds : pas de décomposition.
              </p>
            )}
            <div className="grid grid-cols-2 gap-2 text-sm sm:grid-cols-4">
              <Kpi label="Actif" value={gbp(d.closing?.total_assets_gbp)} />
              <Kpi label="NAV" value={gbp(d.closing?.fund_nav)} />
              <Kpi label="Valeur de part" value={gbp(d.closing?.share_value)} />
              <Kpi label="Parts fin" value={num(d.closing?.units_close, 6)} />
            </div>
            {d.closing?.controls && (
              <pre className="bg-muted max-h-64 overflow-auto rounded p-2 text-xs">
                {JSON.stringify(d.closing.controls, null, 2)}
              </pre>
            )}
          </Loading>
        </DialogContent>
      </Dialog>
    </>
  );
}

export function ClosingsTab() {
  const closings = useDcaQuery<Row[]>("list_closings");
  return (
    <Section
      title="Clôtures mensuelles du fonds"
      description="Le calcul valorise tout le fonds en fin de mois (comptes Orus, banque, créances ouvertes). Le prix de part publié est le prix d'émission de tout nouvel entrant. La publication émet les parts et est irréversible."
      actions={
        <>
          <ActionButton
            label="Calculer une clôture"
            title="Calculer une clôture"
            action="compute_closing"
            fields={[
              { name: "period", label: "Mois", type: "month", required: true },
              ...COMPUTE_FIELDS,
            ]}
            variant="default"
          />
        </>
      }
    >
      <Loading loading={closings.isLoading} error={closings.error}>
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Mois</TableHead>
              <TableHead>Statut</TableHead>
              <TableHead className="text-right">Actif</TableHead>
              <TableHead className="text-right">NAV</TableHead>
              <TableHead className="text-right">Part</TableHead>
              <TableHead className="text-right">Perf.</TableHead>
              <TableHead className="text-right">Parts fin</TableHead>
              <TableHead />
            </TableRow>
          </TableHeader>
          <TableBody>
            {(closings.data ?? []).length === 0 && <Empty cols={8} />}
            {(closings.data ?? []).map((c) => {
              const period = month(c.period);
              return (
                <TableRow key={c.period}>
                  <TableCell className="font-medium">
                    {period}
                    {c.provisional && (
                      <span className="text-muted-foreground text-xs"> (provisoire)</span>
                    )}
                  </TableCell>
                  <TableCell>
                    <StatusBadge value={c.status} />
                  </TableCell>
                  <TableCell className="text-right">{gbp(c.totalAssetsGbp)}</TableCell>
                  <TableCell className="text-right">{gbp(c.navGbp)}</TableCell>
                  <TableCell className="text-right">{gbp(c.price)}</TableCell>
                  <TableCell className="text-right">
                    {c.returnPct != null ? `${num(c.returnPct)} %` : "—"}
                  </TableCell>
                  <TableCell className="text-right font-mono">{num(c.unitsClose, 6)}</TableCell>
                  <TableCell className="space-x-1 whitespace-nowrap text-right">
                    <ClosingDetail period={period} />
                    {c.status === "draft" && (
                      <>
                        <ActionButton
                          label="Calculer"
                          title={`Calculer ${period}`}
                          action="compute_closing"
                          fixed={{ period }}
                          fields={COMPUTE_FIELDS}
                        />
                        <ActionButton
                          label="Valider"
                          title={`Valider ${period}`}
                          action="validate_closing"
                          fixed={{ period }}
                          fields={[
                            { name: "anomalyComment", label: "Commentaire", type: "textarea" },
                          ]}
                        />
                      </>
                    )}
                    {c.status === "validated" && (
                      <>
                        <ActionButton
                          label="Repasser en brouillon"
                          title=""
                          action="reset_closing"
                          fixed={{ period }}
                          fields={[]}
                          variant="ghost"
                        />
                        <ActionButton
                          label="Publier"
                          title={`Publier ${period}`}
                          description="Émet les parts aux souscripteurs dans le registre. Irréversible."
                          action="publish_closing"
                          fixed={{ period }}
                          fields={[
                            { name: "documentReference", label: "Référence de l'arrêté NAV" },
                          ]}
                          variant="default"
                          confirm={`Publier définitivement la clôture ${period} ?`}
                        />
                      </>
                    )}
                  </TableCell>
                </TableRow>
              );
            })}
          </TableBody>
        </Table>
      </Loading>
    </Section>
  );
}

export function RegisterTab() {
  const register = useDcaQuery<Row>("get_register");
  const r = register.data ?? {};
  const gap = Number(r.inv3Gap ?? 0);
  return (
    <div className="space-y-4">
      <Section
        title="Détenteurs"
        description={`Total registre ${num(r.totalUnits, 6)} parts · dernière clôture publiée ${month(r.latestPublished?.period)} : ${num(r.latestPublished?.unitsClose, 6)} parts`}
      >
        <Loading loading={register.isLoading} error={register.error}>
          {Math.abs(gap) > 0.000001 && (
            <p className="text-destructive mb-2 text-sm">
              INV-3 : écart registre / clôture de {num(gap, 6)} parts.
            </p>
          )}
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Détenteur</TableHead>
                <TableHead className="text-right">Parts</TableHead>
                <TableHead className="text-right">Valeur</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {((r.holders ?? []) as Row[]).map((h) => (
                <TableRow key={h.userId ?? "none"}>
                  <TableCell>
                    {h.userId ? h.name : <span className="text-destructive">Non attribuées</span>}
                  </TableCell>
                  <TableCell className="text-right font-mono">{num(h.units, 6)}</TableCell>
                  <TableCell className="text-right">{gbp(h.valueGbp)}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Loading>
      </Section>
      <Section
        title="Mouvements de parts"
        description="Registre en écriture seule : une erreur se corrige par contrepassation."
      >
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Mois</TableHead>
              <TableHead>Détenteur</TableHead>
              <TableHead>Sens</TableHead>
              <TableHead className="text-right">GBP</TableHead>
              <TableHead className="text-right">Prix</TableHead>
              <TableHead className="text-right">Parts</TableHead>
              <TableHead />
            </TableRow>
          </TableHeader>
          <TableBody>
            {((r.lines ?? []) as Row[]).length === 0 && <Empty cols={7} />}
            {((r.lines ?? []) as Row[]).map((l) => (
              <TableRow key={l.id}>
                <TableCell>{month(l.period)}</TableCell>
                <TableCell>
                  {l.userId ? l.name : <span className="text-destructive">Non attribuée</span>}
                </TableCell>
                <TableCell>
                  {l.direction}
                  {l.reason && <div className="text-muted-foreground text-xs">{l.reason}</div>}
                </TableCell>
                <TableCell className="text-right">{gbp(l.amountGbp)}</TableCell>
                <TableCell className="text-right">{gbp(l.price)}</TableCell>
                <TableCell className="text-right font-mono">{num(l.units, 6)}</TableCell>
                <TableCell className="space-x-1 whitespace-nowrap text-right">
                  {!l.userId && (
                    <ActionButton
                      label="Attribuer"
                      title="Attribuer les parts"
                      action="attribute_units"
                      fixed={{ ledgerId: l.id }}
                      fields={[
                        {
                          name: "userId",
                          label: "Actionnaire",
                          type: "shareholder",
                          required: true,
                        },
                      ]}
                    />
                  )}
                  {!l.reversesId && (
                    <ActionButton
                      label="Contrepasser"
                      title="Contrepasser la ligne"
                      action="reverse_unit_entry"
                      fixed={{ ledgerId: l.id }}
                      fields={[
                        { name: "reason", label: "Motif", type: "textarea", required: true },
                        { name: "reassignToUserId", label: "Réattribuer à", type: "shareholder" },
                      ]}
                      variant="ghost"
                      confirm="Créer une écriture de contrepassation ?"
                    />
                  )}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </Section>
    </div>
  );
}

export function ChargesTab() {
  const charges = useDcaQuery<Row[]>("list_charges");
  const flows = useDcaQuery<Row[]>("list_internal_flows");
  return (
    <div className="space-y-4">
      <Section
        title="Charges"
        actions={
          <ActionButton
            label="Ajouter une charge"
            title="Charge du fonds"
            action="record_charge"
            fields={CHARGE_FIELDS}
            variant="default"
          />
        }
      >
        <Loading loading={charges.isLoading} error={charges.error}>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Mois</TableHead>
                <TableHead>Libellé</TableHead>
                <TableHead className="text-right">Montant</TableHead>
                <TableHead className="text-right">GBP</TableHead>
                <TableHead>Imputation</TableHead>
                <TableHead>Créance</TableHead>
                <TableHead />
              </TableRow>
            </TableHeader>
            <TableBody>
              {(charges.data ?? []).length === 0 && <Empty cols={7} />}
              {(charges.data ?? []).map((c) => (
                <TableRow key={c.id}>
                  <TableCell>{month(c.period)}</TableCell>
                  <TableCell>
                    {c.label}
                    {Number(c.bank_allocated) < Number(c.amount) && (
                      <Badge variant="destructive" className="ml-1">À rapprocher</Badge>
                    )}
                    {c.decision && (
                      <div className="text-muted-foreground text-xs">{c.decision}</div>
                    )}
                  </TableCell>
                  <TableCell className="text-right">
                    {num(c.amount)} {c.currency}
                  </TableCell>
                  <TableCell className="text-right">{gbp(c.amount_gbp)}</TableCell>
                  <TableCell>{c.allocation}</TableCell>
                  <TableCell>
                    {c.receivable_status !== "not_applicable" && (
                      <>
                        <StatusBadge value={c.resolution === "waived" ? "Abandonnée" : Number(c.remaining_gbp) === 0 ? "Soldée" : c.resolution === "retained" ? "Close · actif conservé" : "open"} />{" "}
                        {gbp(c.remaining_gbp)}
                      </>
                    )}
                  </TableCell>
                  <TableCell className="space-x-1 text-right">
                    {Number(c.bank_allocated) < Number(c.amount) && (
                      <ActionButton label="Rapprocher" title="Rapprocher la charge historique"
                        action="match_bank_entry" fixed={{ kind: "charge_debit", targetId: c.id }}
                        initial={{ amount: Number(c.amount) - Number(c.bank_allocated) }}
                        fields={[
                          { name: "transactionId", label: "Transaction débitée", type: "transaction", direction: "debit", required: true },
                          { name: "amount", label: "Montant affecté", type: "number", required: true },
                          { name: "amountGbp", label: "Montant GBP", type: "number" },
                          { name: "fxRate", label: "Taux vers GBP", type: "number" },
                        ]} />
                    )}
                    {Number(c.remaining_gbp) > 0 && (
                      <ActionButton label="Remboursement" title="Rapprocher un remboursement"
                        action="match_bank_entry" fixed={{ kind: "charge_reimbursement", targetId: c.id }}
                        fields={[
                          { name: "transactionId", label: "Transaction reçue", type: "transaction", direction: "credit", required: true },
                          { name: "amount", label: "Montant reçu", type: "number", required: true },
                          { name: "amountGbp", label: "Montant GBP", type: "number" },
                          { name: "fxRate", label: "Taux vers GBP", type: "number" },
                        ]} />
                    )}
                    {Number(c.remaining_gbp) > 0 && !c.resolution && (
                      <ActionButton label="Clore" title="Clore la créance partiellement remboursée"
                        description="Choisissez retained pour conserver le solde à l'actif, ou waived pour l'abandonner."
                        action="resolve_charge_receivable" fixed={{ chargeId: c.id }}
                        fields={[
                          { name: "resolution", label: "Décision", type: "select", options: ["retained", "waived"], required: true },
                          { name: "reason", label: "Justification", type: "textarea", required: true },
                        ]} />
                    )}
                    {c.resolution_id && (
                      <ActionButton label="Annuler décision" title="Annuler la décision sur la créance"
                        action="reverse_charge_resolution" fixed={{ resolutionId: c.resolution_id }}
                        fields={[{ name: "reason", label: "Motif de correction", type: "textarea", required: true }]} />
                    )}
                    <ActionButton
                      label="Modifier"
                      title="Modifier la charge"
                      action="update_charge"
                      fixed={{ chargeId: c.id }}
                      initial={{ decision: c.decision, notes: c.notes }}
                      fields={[
                        { name: "decision", label: "Décision" },
                        { name: "notes", label: "Notes", type: "textarea" },
                      ]}
                      variant="ghost"
                    />
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Loading>
      </Section>
      <Section
        title="Flux internes"
        description="Transferts entre comptes du fonds et leurs coûts."
        actions={
          <ActionButton
            label="Ajouter un flux"
            title="Flux interne"
            action="record_internal_flow"
            fields={FLOW_FIELDS}
            variant="default"
          />
        }
      >
        <Loading loading={flows.isLoading} error={flows.error}>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Mois</TableHead>
                <TableHead>De → Vers</TableHead>
                <TableHead className="text-right">Montant</TableHead>
                <TableHead className="text-right">Frais GBP</TableHead>
                <TableHead>Justification</TableHead>
                <TableHead />
              </TableRow>
            </TableHeader>
            <TableBody>
              {(flows.data ?? []).length === 0 && <Empty cols={6} />}
              {(flows.data ?? []).map((f) => (
                <TableRow key={f.id}>
                  <TableCell>{month(f.period)}</TableCell>
                  <TableCell>
                    {f.from_pocket} → {f.to_pocket}
                  </TableCell>
                  <TableCell className="space-x-1 text-right">
                    {Number(f.bank_allocated) < Number(f.amount) && (
                      <ActionButton label="Rapprocher" title="Rapprocher le flux historique"
                        action="match_bank_entry" fixed={{ kind: "internal_flow", targetId: f.id }}
                        initial={{ amount: Number(f.amount) - Number(f.bank_allocated) }}
                        fields={[
                          { name: "transactionId", label: "Transaction bancaire", type: "transaction", required: true },
                          { name: "amount", label: "Montant affecté", type: "number", required: true },
                          { name: "amountGbp", label: "Montant GBP", type: "number" },
                          { name: "fxRate", label: "Taux vers GBP", type: "number" },
                        ]} />
                    )}
                    {num(f.amount)} {f.currency}
                  </TableCell>
                  <TableCell className="text-right">{gbp(f.fees_gbp)}</TableCell>
                  <TableCell className="max-w-xs truncate">
                    {f.justification ?? <span className="text-destructive">À justifier</span>}
                  </TableCell>
                  <TableCell className="text-right">
                    <ActionButton
                      label="Modifier"
                      title="Modifier le flux"
                      action="update_internal_flow"
                      fixed={{ flowId: f.id }}
                      initial={{
                        justification: f.justification,
                        notes: f.notes,
                      }}
                      fields={[
                        { name: "justification", label: "Justification", type: "textarea" },
                        { name: "notes", label: "Notes", type: "textarea" },
                      ]}
                      variant="ghost"
                    />
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Loading>
      </Section>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Forecast (DFC-DCA-002 §3.2.5)
// ---------------------------------------------------------------------------

const DEFAULT_SCENARIOS = [
  { name: "haut", monthlyReturnPct: 2 },
  { name: "central", monthlyReturnPct: 0.4 },
  { name: "bas", monthlyReturnPct: -1 },
];

const FORECAST_FIELDS: [string, string][] = [
  ["annualAttritionPct", "Attrition annuelle des engagements (%)"],
  ["pipelineProbabilityPct", "Probabilité de conversion du pipeline (%)"],
  ["monthlyFixedChargesGbp", "Charges fixes mensuelles (GBP)"],
  ["cashGbp", "Trésorerie de départ (GBP)"],
  ["minCashGbp", "Réserve minimale de trésorerie (GBP)"],
  ["dilutionAlertPct", "Seuil d'alerte de dilution (%)"],
];

function ForecastForm({ hypotheses }: { hypotheses: Row | undefined }) {
  const [open, setOpen] = useState(false);
  const [scenarios, setScenarios] = useState<{ name: string; rate: string }[]>([]);
  const [values, setValues] = useState<Record<string, string>>({});
  const [force, setForce] = useState(false);
  const mutation = useDcaMutation<Row>();
  const { toast } = useToast();

  const openDialog = () => {
    const previous: Row[] = hypotheses?.scenarios ?? DEFAULT_SCENARIOS;
    setScenarios(previous.map((s) => ({ name: s.name, rate: text(s.monthlyReturnPct) })));
    setValues(
      Object.fromEntries(
        FORECAST_FIELDS.map(([k]) => [k, k === "cashGbp" ? "" : text(hypotheses?.[k])]),
      ),
    );
    setForce(false);
    setOpen(true);
  };

  const submit = () => {
    const args: DcaArgs = {
      scenarios: scenarios
        .filter((s) => s.name.trim() && s.rate.trim())
        .map((s) => ({ name: s.name.trim(), monthlyReturnPct: Number(s.rate.replace(",", ".")) })),
      force,
    };
    for (const [k] of FORECAST_FIELDS) {
      const raw = values[k]?.trim();
      if (raw) args[k] = Number(raw.replace(",", "."));
    }
    mutation.mutate(
      { name: "compute_forecast", args },
      {
        onSuccess: (r) => {
          setOpen(false);
          toast({
            title: r?.cached ? "Prévision identique de moins de 24 h" : "Prévision calculée",
          });
        },
        onError: (e) =>
          toast({ title: "Refusé", description: (e as Error).message, variant: "destructive" }),
      },
    );
  };

  return (
    <>
      <Button size="sm" onClick={openDialog}>
        Calculer une prévision
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>Prévision du programme</DialogTitle>
            <DialogDescription>
              Les hypothèses laissées vides reprennent la prévision précédente. Trois scénarios au
              minimum (rendement mensuel en %).
            </DialogDescription>
          </DialogHeader>
          <div className="grid gap-3">
            {scenarios.map((s, i) => (
              <div key={i} className="grid grid-cols-2 gap-2">
                <Input
                  value={s.name}
                  onChange={(e) =>
                    setScenarios((p) =>
                      p.map((x, j) => (j === i ? { ...x, name: e.target.value } : x)),
                    )
                  }
                />
                <Input
                  inputMode="decimal"
                  value={s.rate}
                  onChange={(e) =>
                    setScenarios((p) =>
                      p.map((x, j) => (j === i ? { ...x, rate: e.target.value } : x)),
                    )
                  }
                />
              </div>
            ))}
            <Button
              size="sm"
              variant="ghost"
              onClick={() => setScenarios((p) => [...p, { name: "", rate: "" }])}
            >
              Ajouter un scénario
            </Button>
            {FORECAST_FIELDS.map(([k, label]) => (
              <div key={k} className="grid gap-1.5">
                <Label>{label}</Label>
                <Input
                  inputMode="decimal"
                  value={values[k] ?? ""}
                  onChange={(e) => setValues((p) => ({ ...p, [k]: e.target.value }))}
                />
              </div>
            ))}
            <label className="flex items-center gap-2 text-sm">
              <input type="checkbox" checked={force} onChange={(e) => setForce(e.target.checked)} />
              Recalculer même si une prévision identique a moins de 24 h
            </label>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setOpen(false)}>
              Annuler
            </Button>
            <Button disabled={mutation.isPending} onClick={submit}>
              {mutation.isPending ? "…" : "Calculer"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

function ForecastTab() {
  const forecast = useDcaQuery<Row | null>("get_forecast");
  const history = useDcaQuery<Row[]>("list_forecasts");
  const f = forecast.data;
  const results: Row = f?.results ?? {};
  const projection: Row = results.projection ?? {};
  const scenarios: Row[] = projection.scenarios ?? [];
  const realised: Row = results.realised ?? {};
  const cash: Row = projection.cash ?? {};
  const [selected, setSelected] = useState("");
  const shown = scenarios.find((s) => s.name === selected) ?? scenarios[0];

  return (
    <div className="space-y-4">
      <Section
        title="Prévisionnel"
        description="Projection de la collecte, du prix de part, de la dilution, de la viabilité du budget de coûts et du besoin de trésorerie jusqu'à la fin du programme."
        actions={<ForecastForm hypotheses={f?.hypotheses} />}
      >
        <Loading loading={forecast.isLoading} error={forecast.error}>
          {!f ? (
            <p className="text-muted-foreground text-sm">Aucune prévision calculée.</p>
          ) : (
            <div className="space-y-4">
              <p className="text-muted-foreground text-xs">
                Calculée le {day(f.createdAt)} par {text(f.createdBy)} · base {month(f.basePeriod)}{" "}
                · {month(projection.firstMonth)} → {month(projection.lastMonth)}
              </p>
              {(results.warnings ?? []).map((w: string) => (
                <p key={w} className="text-sm text-amber-600">
                  {w}
                </p>
              ))}
              <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
                <Kpi
                  label="Performance cumulée"
                  value={
                    realised.cumulativeReturnPct != null
                      ? `${num(realised.cumulativeReturnPct)} %`
                      : "—"
                  }
                  hint={`${text(realised.closings)} clôtures publiées`}
                />
                <Kpi
                  label="Performance annualisée"
                  value={
                    realised.annualisedReturnPct != null
                      ? `${num(realised.annualisedReturnPct)} %`
                      : "—"
                  }
                  hint={text(realised.annualisationNote) || undefined}
                />
                <Kpi
                  label="Estimation du mois en cours"
                  value={results.estimate ? gbp(results.estimate.price) : "—"}
                  hint={
                    results.estimate ? `brouillon ${month(results.estimate.period)}` : undefined
                  }
                />
                <Kpi
                  label="Besoin de trésorerie"
                  value={gbp(cash.needGbp)}
                  hint={`solde min. ${gbp(cash.minBalanceGbp)} (${month(cash.minBalanceMonth)})`}
                />
              </div>
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>Scénario</TableHead>
                    <TableHead className="text-right">Rdt/mois</TableHead>
                    <TableHead className="text-right">Collecte</TableHead>
                    <TableHead className="text-right">Parts créées</TableHead>
                    <TableHead className="text-right">Part fin</TableHead>
                    <TableHead className="text-right">NAV fin</TableHead>
                    <TableHead className="text-right">Dilution</TableHead>
                    <TableHead>Viable dès</TableHead>
                    <TableHead>Alerte dilution</TableHead>
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {scenarios.map((s) => (
                    <TableRow
                      key={s.name}
                      className="cursor-pointer"
                      onClick={() => setSelected(s.name)}
                      data-state={s === shown ? "selected" : undefined}
                    >
                      <TableCell className="font-medium">{s.name}</TableCell>
                      <TableCell className="text-right">{num(s.monthlyReturnPct)} %</TableCell>
                      <TableCell className="text-right">{gbp(s.collectionTotalGbp)}</TableCell>
                      <TableCell className="text-right font-mono">
                        {num(s.unitsCreatedTotal, 4)}
                      </TableCell>
                      <TableCell className="text-right">{gbp(s.priceEnd)}</TableCell>
                      <TableCell className="text-right">{gbp(s.navEndGbp)}</TableCell>
                      <TableCell className="text-right">{num(s.dilutionEndPct)} %</TableCell>
                      <TableCell>
                        {s.viabilityMonth ? (
                          month(s.viabilityMonth)
                        ) : (
                          <Badge variant="destructive">jamais</Badge>
                        )}
                        <span className="text-muted-foreground text-xs">
                          {" "}
                          ({text(s.monthsOverBudget)} mois hors budget)
                        </span>
                      </TableCell>
                      <TableCell>
                        {s.dilutionAlertMonth ? month(s.dilutionAlertMonth) : "—"}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
          )}
        </Loading>
      </Section>
      {shown && (
        <Section title={`Projection mensuelle — scénario ${text(shown.name)}`}>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Mois</TableHead>
                <TableHead className="text-right">Collecte</TableHead>
                <TableHead className="text-right">Part</TableHead>
                <TableHead className="text-right">Parts créées</TableHead>
                <TableHead className="text-right">Parts</TableHead>
                <TableHead className="text-right">NAV</TableHead>
                <TableHead className="text-right">Dilution</TableHead>
                <TableHead className="text-right">Charges / NAV</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {(shown.months ?? []).map((m: Row) => (
                <TableRow key={m.month}>
                  <TableCell>{month(m.month)}</TableCell>
                  <TableCell className="text-right">{gbp(m.collectionGbp)}</TableCell>
                  <TableCell className="text-right">{gbp(m.price)}</TableCell>
                  <TableCell className="text-right font-mono">{num(m.unitsCreated, 4)}</TableCell>
                  <TableCell className="text-right font-mono">{num(m.units, 4)}</TableCell>
                  <TableCell className="text-right">{gbp(m.navGbp)}</TableCell>
                  <TableCell className="text-right">{num(m.dilutionPct)} %</TableCell>
                  <TableCell className="text-right">
                    {m.chargesRatioPct != null ? `${num(m.chargesRatioPct)} %` : "—"}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Section>
      )}
      <Section title="Historique des prévisions">
        <Loading loading={history.isLoading} error={history.error}>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Date</TableHead>
                <TableHead>Par</TableHead>
                <TableHead>Base</TableHead>
                <TableHead>Scénarios</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {(history.data ?? []).length === 0 && <Empty cols={4} />}
              {(history.data ?? []).map((h) => (
                <TableRow key={h.id}>
                  <TableCell>{text(h.createdAt).slice(0, 16).replace("T", " ")}</TableCell>
                  <TableCell>{text(h.createdBy)}</TableCell>
                  <TableCell>{month(h.basePeriod)}</TableCell>
                  <TableCell>
                    {(h.scenarios ?? [])
                      .map((s: Row) => `${s.name} ${num(s.monthlyReturnPct)} %`)
                      .join(" · ")}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Loading>
      </Section>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Settlement (DFC-DCA-002 §3.2.6)
// ---------------------------------------------------------------------------

const PLAN_FIELDS: Field[] = [
  { name: "batchName", label: "Nom du lot" },
  { name: "conversionDate", label: "Date de conversion", type: "date" },
  { name: "ticker", label: "Titre de destination (ticker)" },
  { name: "pricePerUnitGbp", label: "Prix de part (défaut : dernier publié)", type: "number" },
  { name: "executionPriceGbp", label: "Prix d'exécution attendu (GBP)", type: "number" },
  { name: "conversionRatio", label: "Ratio de conversion (titres par part)", type: "number" },
  { name: "cashAvailableGbp", label: "Trésorerie disponible (GBP)", type: "number" },
  { name: "notes", label: "Notes", type: "textarea" },
];

const LIMIT_FIELDS: Field[] = [
  { name: "grossLeverage", label: "Levier brut après création", type: "number" },
  { name: "grossExposurePct", label: "Exposition brute après création (%)", type: "number" },
  {
    name: "maxConcentrationPct",
    label: "Plus grosse ligne après création (% NAV)",
    type: "number",
  },
  { name: "drawdownPct", label: "Drawdown actuel (%, négatif)", type: "number" },
  {
    name: "costRatioPct",
    label: "Coûts annuels / NAV (%, défaut : 12 derniers mois)",
    type: "number",
  },
];

const G0_FIELDS: Field[] = [
  { name: "g0Limits.maxGrossLeverage", label: "Levier brut max", type: "number" },
  { name: "g0Limits.maxGrossExposurePct", label: "Exposition brute max (%)", type: "number" },
  { name: "g0Limits.concentrationSoftPct", label: "Concentration — alerte (%)", type: "number" },
  { name: "g0Limits.concentrationHardPct", label: "Concentration — limite (%)", type: "number" },
  { name: "g0Limits.drawdownStopPct", label: "Stop drawdown (%, négatif)", type: "number" },
];

const FILL_FIELDS: Field[] = [
  {
    name: "orderStatus",
    label: "Statut",
    type: "select",
    options: ["FILLED", "PARTIAL", "REJECTED"],
    required: true,
  },
  { name: "orderId", label: "N° d'ordre broker" },
  { name: "fillPrice", label: "Prix d'exécution", type: "number" },
  { name: "fillQuantity", label: "Quantité exécutée", type: "number" },
  { name: "commissionGbp", label: "Commission (GBP)", type: "number" },
  { name: "notes", label: "Notes", type: "textarea" },
];

function OrdersButton({ batchId }: { batchId: string }) {
  const { toast } = useToast();
  const download = async () => {
    try {
      const r = await dcaAction<Row>("get_settlement_orders", { batchId });
      const url = URL.createObjectURL(new Blob([r.csv], { type: "text/csv" }));
      const a = document.createElement("a");
      a.href = url;
      a.download = r.filename;
      a.click();
      URL.revokeObjectURL(url);
    } catch (e) {
      toast({ title: "Refusé", description: (e as Error).message, variant: "destructive" });
    }
  };
  return (
    <Button size="sm" variant="outline" onClick={download}>
      Fichier d'ordres (CSV)
    </Button>
  );
}

function SettlementTab() {
  const settlement = useDcaQuery<Row | null>("get_settlement");
  const overview = useDcaQuery<Row>("get_overview");
  const b = settlement.data;
  const g0: Row = overview.data?.program?.g0_limits ?? {};
  const g0Initial = Object.fromEntries(Object.entries(g0).map(([k, v]) => [`g0Limits.${k}`, v]));
  const status = b?.status as string | undefined;
  const fixed = b ? { batchId: b.id } : {};
  const report: Row | null = b?.limit_checks ?? null;
  const need: Row = b?.cashNeed ?? {};

  return (
    <div className="space-y-4">
      <Section
        title="Règlement (conversion des parts)"
        description="Planifier le lot, contrôler les limites G0, faire approuver par le CIO, exécuter chez le broker, puis confirmer chaque ligne."
        actions={
          <>
            <ActionButton
              label="Limites G0"
              title="Limites G0 (DFC-PARAM-001)"
              action="update_program"
              fields={G0_FIELDS}
              initial={g0Initial}
            />
            {(!b || status === "planned" || status === "reversed" || status === "completed") && (
              <ActionButton
                label={status === "planned" ? "Recalculer le lot" : "Planifier le règlement"}
                title="Planifier le règlement"
                description="Une ligne par détenteur du registre, valorisée au dernier prix publié."
                action="plan_settlement"
                fields={PLAN_FIELDS}
                variant="default"
              />
            )}
          </>
        }
      >
        <Loading loading={settlement.isLoading} error={settlement.error}>
          {!b ? (
            <p className="text-muted-foreground text-sm">Aucun lot de règlement.</p>
          ) : (
            <div className="space-y-4">
              <div className="flex flex-wrap items-center gap-2">
                <span className="font-medium">{text(b.batch_name)}</span>
                <StatusBadge value={status} />
                <span className="text-muted-foreground text-xs">
                  conversion {day(b.conversion_date)} · {text(b.ticker) || "ticker non défini"} ·
                  prix de part {gbp(b.price_per_unit_gbp)} ({month(b.price_period)})
                </span>
              </div>
              <div className="grid grid-cols-2 gap-3 lg:grid-cols-4">
                <Kpi label="Parts" value={num(b.units_total, 6)} />
                <Kpi label="Montant à acheter" value={gbp(b.amount_gbp_total)} />
                <Kpi label="Trésorerie disponible" value={gbp(b.cash_available_gbp)} />
                <Kpi
                  label="Besoin de trésorerie"
                  value={gbp(need.needGbp)}
                  hint={
                    need.needPctOfNav != null ? (
                      <span className={need.alert ? "text-destructive" : undefined}>
                        {num(need.needPctOfNav)} % de la NAV{need.alert ? " — alerte" : ""}
                      </span>
                    ) : undefined
                  }
                />
              </div>
              <div className="flex flex-wrap gap-2">
                {status === "planned" && (
                  <>
                    <ActionButton
                      label="Contrôler les limites"
                      title="Contrôle des limites G0"
                      description="Une limite dépassée ou non mesurée bloque l'approbation."
                      action="check_settlement_limits"
                      fixed={fixed}
                      fields={LIMIT_FIELDS}
                    />
                    <ActionButton
                      label="Approuver (CIO)"
                      title=""
                      action="approve_settlement"
                      fixed={fixed}
                      fields={[]}
                      variant="default"
                      confirm="Approuver ce lot de règlement ?"
                    />
                  </>
                )}
                {status === "approved" && (
                  <ActionButton
                    label="Lancer l'exécution"
                    title=""
                    action="start_settlement_execution"
                    fixed={fixed}
                    fields={[]}
                    variant="default"
                  />
                )}
                {(status === "approved" ||
                  status === "execution_in_progress" ||
                  status === "completed") && <OrdersButton batchId={b.id} />}
                {status !== "completed" && status !== "reversed" && (
                  <ActionButton
                    label="Annuler le lot"
                    title="Annuler le lot de règlement"
                    action="cancel_settlement"
                    fixed={fixed}
                    fields={[{ name: "reason", label: "Motif", type: "textarea", required: true }]}
                    variant="ghost"
                  />
                )}
              </div>
              {report && (
                <Table>
                  <TableHeader>
                    <TableRow>
                      <TableHead>Limite G0</TableHead>
                      <TableHead className="text-right">Valeur</TableHead>
                      <TableHead className="text-right">Limite</TableHead>
                      <TableHead>Statut</TableHead>
                    </TableRow>
                  </TableHeader>
                  <TableBody>
                    {(report.checks ?? []).map((c: Row) => (
                      <TableRow key={c.code}>
                        <TableCell>{text(c.label)}</TableCell>
                        <TableCell className="text-right">{num(c.value)}</TableCell>
                        <TableCell className="text-right">{num(c.limit)}</TableCell>
                        <TableCell>
                          <StatusBadge value={c.status} />
                        </TableCell>
                      </TableRow>
                    ))}
                  </TableBody>
                </Table>
              )}
              <Table>
                <TableHeader>
                  <TableRow>
                    <TableHead>Détenteur</TableHead>
                    <TableHead className="text-right">Parts</TableHead>
                    <TableHead className="text-right">Montant</TableHead>
                    <TableHead className="text-right">Ordre</TableHead>
                    <TableHead>Exécution</TableHead>
                    <TableHead />
                  </TableRow>
                </TableHeader>
                <TableBody>
                  {(b.items ?? []).length === 0 && <Empty cols={6} />}
                  {(b.items ?? []).map((i: Row) => (
                    <TableRow key={i.id}>
                      <TableCell className="font-medium">{text(i.holder_name)}</TableCell>
                      <TableCell className="text-right font-mono">{num(i.units, 6)}</TableCell>
                      <TableCell className="text-right">{gbp(i.amount_gbp)}</TableCell>
                      <TableCell className="text-right font-mono">{num(i.order_size, 0)}</TableCell>
                      <TableCell>
                        <StatusBadge value={i.order_status} />
                        {i.fill_price != null && (
                          <span className="text-muted-foreground text-xs">
                            {" "}
                            {num(i.fill_quantity, 0)} @ {num(i.fill_price, 4)}
                          </span>
                        )}
                        {i.confirmed && <Badge variant="default"> confirmé</Badge>}
                      </TableCell>
                      <TableCell className="space-x-1 whitespace-nowrap text-right">
                        {status === "execution_in_progress" && !i.confirmed && (
                          <>
                            <ActionButton
                              label="Exécution"
                              title={`Exécution — ${text(i.holder_name)}`}
                              action="record_settlement_fill"
                              fixed={{ itemId: i.id }}
                              fields={FILL_FIELDS}
                              initial={{
                                orderStatus: i.order_status,
                                orderId: i.order_id,
                                fillPrice: i.fill_price,
                                fillQuantity: i.fill_quantity,
                                commissionGbp: i.commission_gbp,
                              }}
                            />
                            {i.order_status === "FILLED" && (
                              <ActionButton
                                label="Confirmer"
                                title=""
                                action="confirm_settlement_item"
                                fixed={{ itemId: i.id }}
                                fields={[]}
                                variant="default"
                              />
                            )}
                          </>
                        )}
                      </TableCell>
                    </TableRow>
                  ))}
                </TableBody>
              </Table>
            </div>
          )}
        </Loading>
      </Section>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Investor portal (DFC-DCA-002 §3.1)
// ---------------------------------------------------------------------------

const DOCUMENT_TYPES = ["nav_closing", "statement", "other"];
const SUPPORT_STATUSES = ["open", "answered", "closed"];
const DOCUMENT_EDIT_FIELDS: Field[] = [
  { name: "title", label: "Titre" },
  { name: "reference", label: "Référence" },
  { name: "published", label: "Publié", type: "checkbox" },
];
const FAQ_FIELDS: Field[] = [
  { name: "question", label: "Question", required: true },
  { name: "answer", label: "Réponse", type: "textarea", required: true },
  { name: "sortOrder", label: "Ordre", type: "number" },
  { name: "published", label: "Publiée", type: "checkbox" },
];
const RESPOND_FIELDS: Field[] = [
  { name: "response", label: "Réponse", type: "textarea" },
  { name: "status", label: "Statut", type: "select", options: SUPPORT_STATUSES },
];

const readAsDataUrl = (file: File) =>
  new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(reader.result as string);
    reader.onerror = () => reject(reader.error ?? new Error("Lecture du fichier impossible"));
    reader.readAsDataURL(file);
  });

function UploadDocumentButton() {
  const [open, setOpen] = useState(false);
  const [file, setFile] = useState<File | null>(null);
  const [values, setValues] = useState<Record<string, string>>({});
  const mutation = useDcaMutation<Row>();
  const { toast } = useToast();
  const set = (name: string) => (v: string) => setValues((prev) => ({ ...prev, [name]: v }));
  const type = values.documentType ?? "nav_closing";

  const submit = async () => {
    if (!file) return;
    const args: DcaArgs = {
      documentType: type,
      fileName: file.name,
      mimeType: file.type || "application/pdf",
      contentBase64: await readAsDataUrl(file),
    };
    for (const key of ["period", "userId", "title", "reference"]) {
      const value = values[key]?.trim();
      if (value) args[key] = value;
    }
    mutation.mutate(
      { name: "upload_document", args },
      {
        onSuccess: () => {
          setOpen(false);
          toast({ title: "Document publié" });
        },
        onError: (e) =>
          toast({ title: "Refusé", description: (e as Error).message, variant: "destructive" }),
      },
    );
  };

  return (
    <>
      <Button
        size="sm"
        onClick={() => {
          setFile(null);
          setValues({ documentType: "nav_closing" });
          setOpen(true);
        }}
      >
        Déposer un document
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>Document du programme</DialogTitle>
            <DialogDescription>
              Un arrêté de NAV est visible par tous les souscripteurs certifiés ; un relevé
              uniquement par son souscripteur. 5 Mo maximum.
            </DialogDescription>
          </DialogHeader>
          <div className="grid gap-3">
            <div className="grid gap-1.5">
              <Label>Type *</Label>
              <Select value={type} onValueChange={set("documentType")}>
                <SelectTrigger>
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {DOCUMENT_TYPES.map((o) => (
                    <SelectItem key={o} value={o}>
                      {o}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            </div>
            <div className="grid gap-1.5">
              <Label>Fichier *</Label>
              <Input
                type="file"
                accept="application/pdf"
                onChange={(e) => setFile(e.target.files?.[0] ?? null)}
              />
            </div>
            <div className="grid gap-1.5">
              <Label>Mois{type === "nav_closing" && " *"}</Label>
              <Input
                type="month"
                value={values.period ?? ""}
                onChange={(e) => set("period")(e.target.value)}
              />
            </div>
            <div className="grid gap-1.5">
              <Label>Souscripteur{type === "statement" ? " *" : " (vide = tous)"}</Label>
              <ShareholderSelect value={values.userId ?? ""} onChange={set("userId")} />
            </div>
            <div className="grid gap-1.5">
              <Label>Titre</Label>
              <Input value={values.title ?? ""} onChange={(e) => set("title")(e.target.value)} />
            </div>
            <div className="grid gap-1.5">
              <Label>Référence</Label>
              <Input
                value={values.reference ?? ""}
                onChange={(e) => set("reference")(e.target.value)}
              />
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setOpen(false)}>
              Annuler
            </Button>
            <Button
              disabled={
                mutation.isPending ||
                !file ||
                (type === "nav_closing" && !values.period) ||
                (type === "statement" && !values.userId)
              }
              onClick={() => void submit()}
            >
              {mutation.isPending ? "…" : "Déposer"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

function PortalTab() {
  const documents = useDcaQuery<Row[]>("list_documents");
  const requests = useDcaQuery<Row[]>("list_support_requests");
  const faq = useDcaQuery<Row[]>("list_faq");
  const preferences = useDcaQuery<Row[]>("list_investor_preferences");
  const audit = useDcaQuery<Row[]>("list_portal_audit", { limit: 100 });

  return (
    <div className="space-y-4">
      <Section
        title="Documents"
        description="Arrêtés de NAV et relevés téléchargeables par les souscripteurs certifiés (AL-08)."
        actions={<UploadDocumentButton />}
      >
        <Loading loading={documents.isLoading} error={documents.error}>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Mois</TableHead>
                <TableHead>Document</TableHead>
                <TableHead>Destinataire</TableHead>
                <TableHead>Taille</TableHead>
                <TableHead>Publié</TableHead>
                <TableHead />
              </TableRow>
            </TableHeader>
            <TableBody>
              {(documents.data ?? []).length === 0 && <Empty cols={6} />}
              {(documents.data ?? []).map((d) => (
                <TableRow key={d.id}>
                  <TableCell>{month(d.period)}</TableCell>
                  <TableCell>
                    <div className="font-medium">{d.title}</div>
                    <div className="text-muted-foreground text-xs">
                      {d.documentType} · {d.fileName}
                      {d.reference && ` · ${d.reference}`}
                    </div>
                  </TableCell>
                  <TableCell className="text-xs">{d.userId ? d.userId : "Tous"}</TableCell>
                  <TableCell>{num(Number(d.sizeBytes) / 1024, 0)} Ko</TableCell>
                  <TableCell>{d.published ? "Oui" : "Non"}</TableCell>
                  <TableCell className="space-x-1 text-right">
                    <ActionButton
                      label="Modifier"
                      title="Document"
                      action="update_document"
                      fields={DOCUMENT_EDIT_FIELDS}
                      initial={{ title: d.title, reference: d.reference, published: d.published }}
                      fixed={{ id: d.id }}
                      variant="ghost"
                    />
                    <ActionButton
                      label="Supprimer"
                      title="Supprimer"
                      action="delete_document"
                      fields={[]}
                      fixed={{ id: d.id }}
                      variant="ghost"
                      confirm={`Supprimer « ${d.title} » ?`}
                    />
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Loading>
      </Section>

      <Section title="Demandes des souscripteurs">
        <Loading loading={requests.isLoading} error={requests.error}>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Date</TableHead>
                <TableHead>Souscripteur</TableHead>
                <TableHead>Demande</TableHead>
                <TableHead>Statut</TableHead>
                <TableHead />
              </TableRow>
            </TableHeader>
            <TableBody>
              {(requests.data ?? []).length === 0 && <Empty cols={5} />}
              {(requests.data ?? []).map((r) => (
                <TableRow key={r.id}>
                  <TableCell>{day(r.created_at)}</TableCell>
                  <TableCell>
                    <div className="font-medium">{r.name}</div>
                    <div className="text-muted-foreground text-xs">{r.email}</div>
                  </TableCell>
                  <TableCell className="max-w-md">
                    <div className="text-muted-foreground text-xs">{r.subject}</div>
                    <p className="whitespace-pre-wrap">{r.message}</p>
                    {r.response && (
                      <p className="bg-muted mt-1 whitespace-pre-wrap rounded p-2 text-xs">
                        {r.response}
                      </p>
                    )}
                  </TableCell>
                  <TableCell>
                    <StatusBadge value={r.status} />
                  </TableCell>
                  <TableCell className="text-right">
                    <ActionButton
                      label="Répondre"
                      title="Réponse au souscripteur"
                      description="La réponse s'affiche dans le portail du souscripteur."
                      action="respond_support_request"
                      fields={RESPOND_FIELDS}
                      initial={{ response: r.response, status: r.status }}
                      fixed={{ id: r.id }}
                      variant="ghost"
                    />
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Loading>
      </Section>

      <Section
        title="FAQ"
        actions={
          <ActionButton
            label="Ajouter une question"
            title="Question fréquente"
            action="upsert_faq"
            fields={FAQ_FIELDS}
            variant="default"
          />
        }
      >
        <Loading loading={faq.isLoading} error={faq.error}>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Ordre</TableHead>
                <TableHead>Question</TableHead>
                <TableHead>Publiée</TableHead>
                <TableHead />
              </TableRow>
            </TableHeader>
            <TableBody>
              {(faq.data ?? []).length === 0 && <Empty cols={4} />}
              {(faq.data ?? []).map((q) => (
                <TableRow key={q.id}>
                  <TableCell>{q.sort_order}</TableCell>
                  <TableCell className="max-w-md">
                    <div className="font-medium">{q.question}</div>
                    <p className="text-muted-foreground whitespace-pre-wrap text-xs">{q.answer}</p>
                  </TableCell>
                  <TableCell>{q.published ? "Oui" : "Non"}</TableCell>
                  <TableCell className="space-x-1 text-right">
                    <ActionButton
                      label="Modifier"
                      title="Question fréquente"
                      action="upsert_faq"
                      fields={FAQ_FIELDS}
                      initial={{
                        question: q.question,
                        answer: q.answer,
                        sortOrder: q.sort_order,
                        published: q.published,
                      }}
                      fixed={{ id: q.id }}
                      variant="ghost"
                    />
                    <ActionButton
                      label="Supprimer"
                      title="Supprimer"
                      action="delete_faq"
                      fields={[]}
                      fixed={{ id: q.id }}
                      variant="ghost"
                      confirm="Supprimer cette question ?"
                    />
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Loading>
      </Section>

      <Section title="Préférences des souscripteurs">
        <Loading loading={preferences.isLoading} error={preferences.error}>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Souscripteur</TableHead>
                <TableHead>Langue</TableHead>
                <TableHead>Notifications</TableHead>
                <TableHead>Canaux</TableHead>
                <TableHead>Documents</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {(preferences.data ?? []).length === 0 && <Empty cols={5} />}
              {(preferences.data ?? []).map((p) => (
                <TableRow key={p.user_id}>
                  <TableCell>
                    <div className="font-medium">{p.name}</div>
                    <div className="text-muted-foreground text-xs">{p.email}</div>
                  </TableCell>
                  <TableCell>{p.language}</TableCell>
                  <TableCell>{p.notification_frequency}</TableCell>
                  <TableCell>
                    {[p.channel_email && "email", p.channel_sms && "SMS"]
                      .filter(Boolean)
                      .join(", ") || "—"}
                  </TableCell>
                  <TableCell>{p.document_delivery}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Loading>
      </Section>

      <Section title="Journal d'accès au portail" description="100 derniers événements.">
        <Loading loading={audit.isLoading} error={audit.error}>
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Date</TableHead>
                <TableHead>Souscripteur</TableHead>
                <TableHead>Action</TableHead>
                <TableHead>IP</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {(audit.data ?? []).length === 0 && <Empty cols={4} />}
              {(audit.data ?? []).map((a) => (
                <TableRow key={a.id}>
                  <TableCell>{text(a.created_at).slice(0, 16).replace("T", " ")}</TableCell>
                  <TableCell>{a.name}</TableCell>
                  <TableCell>{a.action}</TableCell>
                  <TableCell className="font-mono text-xs">{a.ip_address ?? "—"}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Loading>
      </Section>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Shareholder onboarding (DFC-ORUS-007)
// ---------------------------------------------------------------------------

const STEP_LABELS: Record<string, string> = {
  pre_souscription: "Pré-souscription",
  documentation_legale: "Documentation légale",
  coordonnees_versement: "Coordonnées de versement",
  premier_versement: "Premier versement",
  reporting: "Reporting",
  support: "Support",
  rappels_conversion: "Rappels de conversion",
  lock_up: "Lock-up",
  calcul_versement: "Calcul et versement",
  reception_activation: "Réception et activation",
  reporting_trimestriel: "Reporting trimestriel",
};
const DCA_STEP_KEYS = [
  "pre_souscription",
  "documentation_legale",
  "coordonnees_versement",
  "premier_versement",
  "reporting",
  "support",
  "rappels_conversion",
  "lock_up",
];
const HORS_DCA_STEP_KEYS = [
  "pre_souscription",
  "documentation_legale",
  "calcul_versement",
  "reception_activation",
  "reporting_trimestriel",
  "support",
  "lock_up",
];
const ONBOARDING_STEP_STATUSES = ["A_FAIRE", "EN_COURS", "FAIT", "EN_ATTENTE_CEO", "BLOQUE"];
const QUALIFICATION_VALUES = ["QUALIFIE", "NON_QUALIFIE", "NON_RENSEIGNE"];
const ONBOARDING_VARIANT: Record<string, "default" | "secondary" | "destructive" | "outline"> = {
  FAIT: "default",
  ACTIF: "default",
  QUALIFIE: "default",
  EN_COURS: "secondary",
  EN_ATTENTE_CEO: "destructive",
  EN_ATTENTE: "destructive",
  BLOQUE: "destructive",
  NON_QUALIFIE: "destructive",
  A_FAIRE: "outline",
  NON_RENSEIGNE: "outline",
  ANNULE: "outline",
};
const REQUEST_LABELS: Record<string, string> = {
  FEU_VERT: "Feu vert",
  CONTRE_SIGNATURE: "Contre-signature",
  RAPPROCHEMENT: "Rapprochement du versement",
  ACTIVATION: "Activation",
  HOUSE_OF_COMPANIES: "House of Companies",
  ETAPE: "Étape",
};
const INVITATION_LABELS: Record<string, string> = {
  sent: "Invitation au portail envoyée par email.",
  already_has_access: "Compte déjà confirmé : l'investisseur se connecte avec ses identifiants.",
  not_configured:
    "Invitation non envoyée : ORUS_SUPABASE_SERVICE_ROLE_KEY n'est pas configurée sur le serveur.",
  error: "L'envoi de l'invitation a échoué : voir le journal du dossier.",
};

const stepLabel = (step: unknown) => (typeof step === "string" ? (STEP_LABELS[step] ?? step) : "—");
const dateTime = (value: unknown) =>
  typeof value === "string" ? new Date(value).toLocaleString("fr-FR") : "—";

function OnboardingBadge({ value }: { value: unknown }) {
  if (!value) return <span className="text-muted-foreground">—</span>;
  const label = text(value);
  return <Badge variant={ONBOARDING_VARIANT[label] ?? "outline"}>{label}</Badge>;
}

function NextAction({ action }: { action: Row | null | undefined }) {
  if (!action) return <span className="text-muted-foreground">—</span>;
  const what =
    action.type === "ETAPE" ? stepLabel(action.step) : (REQUEST_LABELS[action.type] ?? action.type);
  return (
    <span>
      <Badge variant={action.actor === "CEO" ? "destructive" : "outline"} className="mr-2">
        {action.actor}
      </Badge>
      {what}
    </span>
  );
}

/** Sends a file (PDF) to an onboarding action as contentBase64. */
function OnboardingUploadButton({
  label,
  title,
  action,
  fixed,
  withTitle = true,
}: {
  label: string;
  title: string;
  action: string;
  fixed: DcaArgs;
  withTitle?: boolean;
}) {
  const [open, setOpen] = useState(false);
  const [file, setFile] = useState<File | null>(null);
  const [docTitle, setDocTitle] = useState("");
  const [note, setNote] = useState("");
  const mutation = useDcaMutation<Row>();
  const { toast } = useToast();

  const submit = async () => {
    if (!file) return;
    const args: DcaArgs = {
      ...fixed,
      fileName: file.name,
      mimeType: file.type || "application/pdf",
      contentBase64: await readAsDataUrl(file),
    };
    if (docTitle.trim()) args.title = docTitle.trim();
    if (note.trim()) args.note = note.trim();
    mutation.mutate(
      { name: action, args },
      {
        onSuccess: () => {
          setOpen(false);
          toast({ title: "Document enregistré" });
        },
        onError: (e) =>
          toast({ title: "Refusé", description: (e as Error).message, variant: "destructive" }),
      },
    );
  };

  return (
    <>
      <Button
        size="sm"
        variant="outline"
        onClick={() => {
          setFile(null);
          setDocTitle("");
          setNote("");
          setOpen(true);
        }}
      >
        {label}
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>{title}</DialogTitle>
            <DialogDescription>PDF ou image, 5 Mo maximum.</DialogDescription>
          </DialogHeader>
          <div className="grid gap-3">
            <div className="grid gap-1.5">
              <Label>Fichier *</Label>
              <Input
                type="file"
                accept="application/pdf,image/*"
                onChange={(e) => setFile(e.target.files?.[0] ?? null)}
              />
            </div>
            {withTitle && (
              <div className="grid gap-1.5">
                <Label>Titre</Label>
                <Input value={docTitle} onChange={(e) => setDocTitle(e.target.value)} />
              </div>
            )}
            <div className="grid gap-1.5">
              <Label>Note</Label>
              <Input value={note} onChange={(e) => setNote(e.target.value)} />
            </div>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setOpen(false)}>
              Annuler
            </Button>
            <Button disabled={mutation.isPending || !file} onClick={() => void submit()}>
              {mutation.isPending ? "…" : "Envoyer"}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  );
}

function ActivateButton({ fileId }: { fileId: string }) {
  const mutation = useDcaMutation<Row>();
  const { toast } = useToast();
  const activate = () => {
    if (
      !window.confirm(
        "Activer l'investisseur ? Il est inscrit comme actionnaire, ses parts sont émises à la prochaine clôture mensuelle et son accès au portail est ouvert.",
      )
    )
      return;
    mutation.mutate(
      { name: "activate_onboarding", args: { fileId } },
      {
        onSuccess: (result) =>
          toast({
            title: "Investisseur activé",
            description: INVITATION_LABELS[text(result?.invitation)] ?? undefined,
            variant:
              result?.invitation === "sent" || result?.invitation === "already_has_access"
                ? undefined
                : "destructive",
          }),
        onError: (e) =>
          toast({ title: "Refusé", description: (e as Error).message, variant: "destructive" }),
      },
    );
  };
  return (
    <Button size="sm" disabled={mutation.isPending} onClick={activate}>
      Activer
    </Button>
  );
}

async function openOnboardingDocument(documentId: string) {
  const doc = await dcaAction<Row>("get_onboarding_document", { documentId });
  const bytes = Uint8Array.from(atob(doc.contentBase64 as string), (c) => c.charCodeAt(0));
  const url = URL.createObjectURL(new Blob([bytes], { type: doc.mimeType as string }));
  window.open(url, "_blank");
  setTimeout(() => URL.revokeObjectURL(url), 60_000);
}

function OnboardingFileDetail({ fileId, onClose }: { fileId: string; onClose: () => void }) {
  const detail = useDcaQuery<Row>("get_onboarding_file", { fileId });
  const { toast } = useToast();
  const d = detail.data ?? {};
  const file: Row = d.file ?? {};
  const steps = (d.steps ?? []) as Row[];
  const requests = (d.requests ?? []) as Row[];
  const documents = (d.documents ?? []) as Row[];
  const events = (d.events ?? []) as Row[];
  const payments = (d.payments ?? []) as Row[];
  const unmatched = (d.unmatchedPayments ?? []) as Row[];
  const open = file.status === "EN_COURS";
  const stepKeys = file.regime === "DCA" ? DCA_STEP_KEYS : HORS_DCA_STEP_KEYS;
  const ordered = requests.filter((r) => r.type === "CONTRE_SIGNATURE" && r.status === "EN_COURS");
  const fixed = { fileId };

  const download = (id: string) =>
    openOnboardingDocument(id).catch((e: Error) =>
      toast({ title: "Téléchargement impossible", description: e.message, variant: "destructive" }),
    );

  const reconcileButton = (p: Row) =>
    open && (p.status === "cashed" || p.status === "unmatched") ? (
      <ActionButton
        label="Rapprocher"
        title="Rapprocher ce versement"
        description={`${num(p.amount)} ${text(p.currency)} du ${day(p.valueDate)} : le versement est rattaché à l'investisseur et l'activation devient possible.`}
        action="reconcile_onboarding_payment"
        fields={[{ name: "note", label: "Note" }]}
        fixed={{ ...fixed, paymentId: p.id }}
      />
    ) : null;

  const paymentRows = (rows: Row[], empty: string) => (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>Date de valeur</TableHead>
          <TableHead>Montant</TableHead>
          <TableHead>Référence</TableHead>
          <TableHead>Statut</TableHead>
          <TableHead />
        </TableRow>
      </TableHeader>
      <TableBody>
        {rows.length === 0 && <Empty cols={5} text={empty} />}
        {rows.map((p) => (
          <TableRow key={p.id}>
            <TableCell>{day(p.valueDate)}</TableCell>
            <TableCell>
              {num(p.amount ?? p.expectedAmount)} {p.currency}
            </TableCell>
            <TableCell className="font-mono text-xs">{p.bankReference ?? ""}</TableCell>
            <TableCell>
              <StatusBadge value={p.status} />
            </TableCell>
            <TableCell className="text-right">{reconcileButton(p)}</TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  );

  return (
    <Loading loading={detail.isLoading} error={detail.error}>
      <div className="space-y-4">
        <Section
          title={`${text(file.name) || text(file.email)} · ${file.regime === "DCA" ? "DCA" : "Hors DCA"}`}
          description={`${text(file.email)} · ouvert le ${day(file.createdAt)} (${text(file.ageDays)} j)${
            file.activatedAt
              ? ` · activé le ${day(file.activatedAt)} par ${text(file.activatedBy)}`
              : ""
          }`}
          actions={
            <>
              {file.qualification === "NON_QUALIFIE" && (
                <ActionButton
                  label="Feu vert"
                  title="Lever le NON_QUALIFIE"
                  action="approve_onboarding_qualification"
                  fields={[{ name: "note", label: "Motif" }]}
                  fixed={fixed}
                />
              )}
              {open && <ActivateButton fileId={fileId} />}
              {file.houseOfCompanies === "A_FAIRE" && (
                <ActionButton
                  label="House of Companies fait"
                  title="Formalités House of Companies effectuées"
                  action="mark_house_of_companies_done"
                  fields={[{ name: "note", label: "Référence ou note" }]}
                  fixed={fixed}
                />
              )}
              <Button size="sm" variant="ghost" onClick={onClose}>
                Fermer
              </Button>
            </>
          }
        >
          <div className="grid grid-cols-2 gap-3 lg:grid-cols-5">
            <Kpi label="Statut" value={<OnboardingBadge value={file.status} />} />
            <Kpi label="Qualification" value={<OnboardingBadge value={file.qualification} />} />
            <Kpi
              label="Étapes faites"
              value={`${text(file.stepsDone)} / ${text(file.stepsTotal)}`}
            />
            <Kpi label="Portail" value={file.portalAccess ? "Ouvert" : "Fermé"} />
            <Kpi
              label="House of Companies"
              value={<OnboardingBadge value={file.houseOfCompanies} />}
            />
          </div>
          <p className="mt-3 text-sm">
            Prochaine action : <NextAction action={file.nextAction} />
            {file.nextAction?.reason && (
              <span className="text-muted-foreground"> · {file.nextAction.reason}</span>
            )}
          </p>
        </Section>

        <Section
          title="Parcours"
          description="Tenu par l'IRO via le MCP ; modifiable ici en cas de besoin."
          actions={
            open && (
              <ActionButton
                label="Mettre à jour une étape"
                title="Mettre à jour une étape"
                action="update_onboarding_step"
                fields={[
                  {
                    name: "step",
                    label: "Étape",
                    type: "select",
                    options: stepKeys,
                    required: true,
                  },
                  {
                    name: "status",
                    label: "Statut",
                    type: "select",
                    options: ONBOARDING_STEP_STATUSES,
                    required: true,
                  },
                  {
                    name: "ceoAction",
                    label: "Action CEO attendue (si EN_ATTENTE_CEO)",
                    type: "select",
                    options: ["FEU_VERT", "CONTRE_SIGNATURE", "RAPPROCHEMENT", "ACTIVATION"],
                  },
                  { name: "note", label: "Note" },
                ]}
                fixed={fixed}
              />
            )
          }
        >
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>#</TableHead>
                <TableHead>Étape</TableHead>
                <TableHead>Statut</TableHead>
                <TableHead>Acteur</TableHead>
                <TableHead>Mis à jour</TableHead>
                <TableHead>Note</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {steps.map((s) => (
                <TableRow
                  key={s.step}
                  className={s.step === file.currentStep ? "bg-muted/50" : undefined}
                >
                  <TableCell>{s.position}</TableCell>
                  <TableCell className="font-medium">{stepLabel(s.step)}</TableCell>
                  <TableCell>
                    <OnboardingBadge value={s.status} />
                  </TableCell>
                  <TableCell className="font-mono text-xs">{s.actor ?? ""}</TableCell>
                  <TableCell>{s.updatedAt ? dateTime(s.updatedAt) : "—"}</TableCell>
                  <TableCell>{s.note ?? ""}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Section>

        <Section title="Demandes au CEO">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Type</TableHead>
                <TableHead>Étape</TableHead>
                <TableHead>Motif</TableHead>
                <TableHead>Statut</TableHead>
                <TableHead>Créée</TableHead>
                <TableHead />
              </TableRow>
            </TableHeader>
            <TableBody>
              {requests.length === 0 && <Empty cols={6} text="Aucune demande" />}
              {requests.map((r) => (
                <TableRow key={r.id}>
                  <TableCell>{REQUEST_LABELS[r.type] ?? r.type}</TableCell>
                  <TableCell>{r.step ? stepLabel(r.step) : "—"}</TableCell>
                  <TableCell>{r.reason ?? ""}</TableCell>
                  <TableCell>
                    <OnboardingBadge value={r.status} />
                  </TableCell>
                  <TableCell>{dateTime(r.createdAt)}</TableCell>
                  <TableCell className="text-right">
                    {r.type === "CONTRE_SIGNATURE" && r.status === "EN_COURS" && (
                      <OnboardingUploadButton
                        label="Déposer le PDF signé"
                        title="PDF contre-signé dans Hangar"
                        action="complete_countersignature"
                        fixed={{ requestId: r.id }}
                      />
                    )}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
          {ordered.length > 0 && (
            <p className="text-muted-foreground mt-2 text-xs">
              Contre-signature ordonnée : un agent (IRO ou MCP Hangar) la réalise et renvoie le PDF
              signé, ou déposez-le vous-même.
            </p>
          )}
        </Section>

        <Section
          title="Documents"
          actions={
            <OnboardingUploadButton
              label="Ajouter un document"
              title="Document du dossier"
              action="add_onboarding_document"
              fixed={fixed}
            />
          }
        >
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Titre</TableHead>
                <TableHead>Type</TableHead>
                <TableHead>Étape</TableHead>
                <TableHead>Déposé</TableHead>
                <TableHead />
              </TableRow>
            </TableHeader>
            <TableBody>
              {documents.length === 0 && <Empty cols={5} text="Aucun document" />}
              {documents.map((doc) => (
                <TableRow key={doc.id}>
                  <TableCell className="font-medium">{doc.title}</TableCell>
                  <TableCell>
                    {doc.kind === "countersigned"
                      ? "Contre-signé"
                      : doc.kind === "to_countersign"
                        ? "À contre-signer"
                        : "Document"}
                  </TableCell>
                  <TableCell>{doc.step ? stepLabel(doc.step) : "—"}</TableCell>
                  <TableCell>
                    {dateTime(doc.createdAt)}
                    <span className="text-muted-foreground font-mono text-xs">
                      {" "}
                      {doc.uploadedBy ?? ""}
                    </span>
                  </TableCell>
                  <TableCell className="space-x-2 text-right">
                    <Button size="sm" variant="ghost" onClick={() => void download(doc.id)}>
                      Ouvrir
                    </Button>
                    {open && doc.kind !== "countersigned" && (
                      <ActionButton
                        label="Contre-signer"
                        title="Ordonner la contre-signature"
                        description={`« ${text(doc.title)} » : la demande attend qu'un agent la signe dans Hangar et renvoie le PDF signé.`}
                        action="request_countersignature"
                        fields={[{ name: "note", label: "Note" }]}
                        fixed={{ ...fixed, documentId: doc.id, step: doc.step ?? undefined }}
                        variant="default"
                      />
                    )}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Section>

        <Section title="Versements de l'investisseur">
          {paymentRows(payments, "Aucun versement rattaché")}
        </Section>

        {open && (
          <Section
            title="Versements reçus non rapprochés"
            description="À rattacher à ce dossier si le libellé correspond à l'investisseur."
          >
            {paymentRows(unmatched, "Aucun versement en attente de rapprochement")}
          </Section>
        )}

        <Section title="Journal">
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Date</TableHead>
                <TableHead>Événement</TableHead>
                <TableHead>Étape</TableHead>
                <TableHead>Acteur</TableHead>
                <TableHead>Note</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {events.length === 0 && <Empty cols={5} />}
              {events.map((e) => (
                <TableRow key={e.id}>
                  <TableCell className="whitespace-nowrap">{dateTime(e.createdAt)}</TableCell>
                  <TableCell className="font-mono text-xs">{e.type}</TableCell>
                  <TableCell>{e.step ? stepLabel(e.step) : "—"}</TableCell>
                  <TableCell className="font-mono text-xs">{e.actor}</TableCell>
                  <TableCell>{e.note ?? ""}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        </Section>
      </div>
    </Loading>
  );
}

export function ShareholderOnboardingView() {
  const files = useDcaQuery<Row[]>("list_onboarding_files");
  const [selected, setSelected] = useState<string | null>(null);

  if (selected) return <OnboardingFileDetail fileId={selected} onClose={() => setSelected(null)} />;

  return (
    <Section
      title="Onboarding des actionnaires"
      description="L'IRO tient l'avancement ; le CEO contre-signe et active."
      actions={
        <ActionButton
          label="Nouveau dossier"
          title="Nouveau dossier d'onboarding"
          description="Choisissez un actionnaire existant, ou saisissez l'email d'un nouvel investisseur : son compte Orus est créé sans accès au portail jusqu'à l'activation."
          action="create_onboarding_file"
          fields={[
            { name: "userId", label: "Actionnaire existant", type: "shareholder" },
            { name: "email", label: "ou email du nouvel investisseur" },
            { name: "fullName", label: "Nom du nouvel investisseur" },
            {
              name: "regime",
              label: "Régime",
              type: "select",
              options: ["DCA", "HORS_DCA"],
              required: true,
            },
            {
              name: "qualification",
              label: "Qualification",
              type: "select",
              options: QUALIFICATION_VALUES,
            },
            { name: "note", label: "Note" },
          ]}
          initial={{ regime: "DCA", qualification: "NON_RENSEIGNE" }}
          variant="default"
        />
      }
    >
      <Loading loading={files.isLoading} error={files.error}>
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Investisseur</TableHead>
              <TableHead>Régime</TableHead>
              <TableHead>Statut</TableHead>
              <TableHead>Étape courante</TableHead>
              <TableHead>Avancement</TableHead>
              <TableHead>Prochaine action</TableHead>
              <TableHead>Âge</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {(files.data ?? []).length === 0 && <Empty cols={7} text="Aucun dossier" />}
            {(files.data ?? []).map((f) => (
              <TableRow key={f.id} className="cursor-pointer" onClick={() => setSelected(f.id)}>
                <TableCell>
                  <div className="font-medium">{f.name ?? f.email}</div>
                  <div className="text-muted-foreground text-xs">{f.email}</div>
                </TableCell>
                <TableCell>{f.regime === "DCA" ? "DCA" : "Hors DCA"}</TableCell>
                <TableCell>
                  <OnboardingBadge value={f.status} />
                </TableCell>
                <TableCell>
                  {f.currentStep ? (
                    <span>
                      {stepLabel(f.currentStep)} <OnboardingBadge value={f.currentStepStatus} />
                    </span>
                  ) : (
                    "—"
                  )}
                </TableCell>
                <TableCell>
                  {text(f.stepsDone)} / {text(f.stepsTotal)}
                </TableCell>
                <TableCell>
                  <NextAction action={f.nextAction} />
                </TableCell>
                <TableCell>{text(f.ageDays)} j</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </Loading>
    </Section>
  );
}

export function ShareholderDcaView() {
  return (
    <Tabs defaultValue="overview" className="space-y-4">
      <TabsList className="flex h-auto flex-wrap justify-start">
        <TabsTrigger value="overview">Synthèse</TabsTrigger>
        <TabsTrigger value="subscribers">Souscripteurs</TabsTrigger>
        <TabsTrigger value="payments">Paiements</TabsTrigger>
        <TabsTrigger value="forecast">Prévisionnel</TabsTrigger>
        <TabsTrigger value="settlement">Règlement</TabsTrigger>
        <TabsTrigger value="portal">Portail</TabsTrigger>
      </TabsList>
      <TabsContent value="overview">
        <OverviewTab />
      </TabsContent>
      <TabsContent value="subscribers">
        <SubscribersTab />
      </TabsContent>
      <TabsContent value="payments">
        <PaymentsTab />
      </TabsContent>
      <TabsContent value="forecast">
        <ForecastTab />
      </TabsContent>
      <TabsContent value="settlement">
        <SettlementTab />
      </TabsContent>
      <TabsContent value="portal">
        <PortalTab />
      </TabsContent>
    </Tabs>
  );
}
