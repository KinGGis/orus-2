/**
 * ShareholderOverviewView - Main overview tab content
 * Styled exactly like the Holdings Insights page
 */
import { Card } from "@wealthfolio/ui/components/ui/card";
import { Skeleton } from "@wealthfolio/ui/components/ui/skeleton";
import { Badge } from "@wealthfolio/ui/components/ui/badge";
import { AmountDisplay, EmptyPlaceholder } from "@wealthfolio/ui";
import { Icons } from "@wealthfolio/ui/components/ui/icons";
import { format } from "date-fns";
import { fr } from "date-fns/locale";
import { AlertCircle, Clock } from "lucide-react";
import { useQuery } from "@tanstack/react-query";

import {
  useShareholder,
  useMyDca,
  DOCUMENT_TYPES,
  orusSupabase,
} from "@/features/orus-integration";
import type { OrusShareholderDocumentRequest } from "@/features/orus-integration";
import { PerformanceCard } from "../components/performance-card";
import { CapitalDistributionChart } from "../components/capital-distribution-chart";

type DocumentType = (typeof DOCUMENT_TYPES)[number];

const formatParts = (value: number) => value.toLocaleString("fr-FR", { maximumFractionDigits: 4 });

// Summary widget - like CashHoldingsWidget
function ParticipationSummaryWidget({
  totalValue,
  currency,
  isLoading,
}: {
  totalValue: number;
  currency: string;
  isLoading: boolean;
}) {
  if (isLoading) {
    return (
      <Card className="p-3 sm:p-3.5">
        <div className="flex items-center justify-between gap-3">
          <Skeleton className="h-5 w-32" />
          <Skeleton className="h-9 w-48" />
        </div>
      </Card>
    );
  }

  return (
    <Card className="p-3 sm:p-3.5">
      <div className="flex items-center justify-between gap-3">
        <div className="flex items-center gap-2.5">
          <div className="min-w-0">
            <p className="text-muted-foreground text-xs font-medium uppercase tracking-wider">
              Valeur totale de vos avoirs
            </p>
            <p className="text-foreground mt-0.5 text-xl font-bold tracking-tight sm:text-2xl">
              <AmountDisplay value={totalValue} currency={currency} />
            </p>
          </div>
        </div>
        <p className="text-muted-foreground text-right text-xs">
          Parts du fonds + sous-fonds private equity
        </p>
      </div>
    </Card>
  );
}

// Stat card - like the donut chart cards
function StatCard({
  title,
  value,
  subValue,
  currency,
  isHighlighted,
  isLoading,
}: {
  title: string;
  value: string | number;
  subValue?: string;
  currency?: string;
  isHighlighted?: boolean;
  isLoading?: boolean;
}) {
  if (isLoading) {
    return (
      <Card className="p-3 sm:p-4">
        <Skeleton className="mb-2 h-4 w-20" />
        <Skeleton className="h-6 w-24" />
      </Card>
    );
  }

  return (
    <Card className={`p-3 sm:p-4 ${isHighlighted ? "border-primary bg-primary/5" : ""}`}>
      <p className="text-muted-foreground text-xs font-medium uppercase tracking-wider">{title}</p>
      <p
        className={`mt-1 text-lg font-semibold tracking-tight ${isHighlighted ? "text-primary" : "text-foreground"}`}
      >
        {currency ? <AmountDisplay value={Number(value)} currency={currency} /> : value}
      </p>
      {subValue && <p className="text-muted-foreground mt-0.5 text-xs">{subValue}</p>}
    </Card>
  );
}

// Pending requests alert widget
function PendingRequestsWidget({
  requests,
}: {
  requests: OrusShareholderDocumentRequest[];
}) {
  if (requests.length === 0) return null;

  return (
    <Card className="border-orange-500/30 bg-orange-500/5 p-3 sm:p-3.5">
      <div className="flex items-center gap-3">
        <AlertCircle className="h-5 w-5 text-orange-500" />
        <div className="flex-1">
          <p className="text-sm font-medium text-orange-600">
            {requests.length} document(s) demandé(s)
          </p>
          <div className="mt-1.5 flex flex-wrap gap-1.5">
            {requests.map((request) => (
              <Badge
                key={request.id}
                variant="outline"
                className="border-orange-500/50 text-orange-600"
              >
                <Clock className="mr-1 h-3 w-3" />
                {DOCUMENT_TYPES.find((t: DocumentType) => t.value === request.document_type)
                  ?.label || request.document_type}
                {request.due_date && (
                  <span className="ml-1 opacity-75">
                    (avant {format(new Date(request.due_date), "dd/MM")})
                  </span>
                )}
              </Badge>
            ))}
          </div>
        </div>
      </div>
    </Card>
  );
}

export function ShareholderOverviewView() {
  const { user, participation, documentRequests, allParticipations, loading } = useShareholder();
  const { data: myDca, isLoading: dcaLoading } = useMyDca();
  const { data: peFirstValuation, isLoading: peLoading } = useQuery({
    queryKey: ["orus", "pe_subfund_valuations", "first"],
    queryFn: async () => {
      const { data, error } = await (orusSupabase as any)
        .from("pe_subfund_valuations")
        .select("value_gbp")
        .order("valuation_date", { ascending: true })
        .limit(1)
        .maybeSingle();
      if (error) throw error;
      return data ? Number(data.value_gbp) : null;
    },
  });
  const isLoading = loading || dcaLoading || peLoading;

  // Two distinct holdings: the private equity sub-fund (initial shareholders'
  // startup stake, valued by manual entry) and the fund units (published closing price).
  const currency = participation?.currency || "GBP";
  const peShares = participation?.shares_count ?? 0;
  const peUnitValue = participation?.share_value ?? 0;
  const peValue = peShares * peUnitValue;
  const peTotalShares = allParticipations.reduce((sum, p) => sum + p.shares_count, 0);
  const peCost =
    peFirstValuation != null && peTotalShares > 0
      ? (peShares * peFirstValuation) / peTotalShares
      : peValue;
  const fundPrice = myDca?.price ?? 0;
  const fundUnits = myDca?.units ?? 0;
  const fundValue = fundUnits * fundPrice;
  const totalValue = peValue + fundValue;
  const invested = peCost + (myDca?.invested ?? 0);

  const peOwnership =
    participation && peTotalShares > 0 ? ((peShares / peTotalShares) * 100).toFixed(2) : "0";
  const fundOwnership =
    myDca?.fundUnits && myDca.fundUnits > 0
      ? ((fundUnits / myDca.fundUnits) * 100).toFixed(2)
      : "0";

  const pendingRequests = documentRequests.filter(
    (r: OrusShareholderDocumentRequest) => r.status === "pending",
  );

  if (!participation && fundUnits === 0 && !isLoading) {
    return (
      <div className="flex items-center justify-center py-16">
        <EmptyPlaceholder
          icon={<Icons.Wallet className="text-muted-foreground h-10 w-10" />}
          title="Aucune participation"
          description="Vous n'avez pas encore de participation enregistrée."
        />
      </div>
    );
  }

  return (
    <div className="space-y-4">
      {/* Row 1: Summary Banner (full width) - Like Cash Balance */}
      <ParticipationSummaryWidget
        totalValue={totalValue}
        currency={currency}
        isLoading={isLoading}
      />

      {/* Row 2: 4 stat cards - Like Currency, Accounts, Classes, Regions */}
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-4">
        <StatCard
          title="Parts du fonds"
          value={formatParts(fundUnits)}
          subValue={`${fundOwnership}% des parts du fonds`}
          isLoading={isLoading}
        />
        <StatCard
          title="Valeur des parts du fonds"
          value={fundValue}
          subValue={
            myDca?.period
              ? `${formatParts(fundUnits)} × ${fundPrice.toLocaleString("fr-FR", { maximumFractionDigits: 4 })} (arrêté ${myDca.period.slice(0, 7)})`
              : undefined
          }
          currency={currency}
          isLoading={isLoading}
        />
        <StatCard
          title="Sous-fonds private equity"
          value={peValue}
          subValue={
            participation
              ? `${formatParts(peShares)} part(s) · ${peOwnership}% du sous-fonds${
                  participation.last_valuation_date
                    ? ` · valorisé le ${format(new Date(participation.last_valuation_date), "dd/MM/yyyy")}`
                    : ""
                }`
              : "Réservé aux actionnaires initiaux"
          }
          currency={currency}
          isLoading={isLoading}
        />
        <StatCard
          title="Date d'investissement"
          value={
            participation?.investment_date
              ? format(new Date(participation.investment_date), "dd MMM yyyy", { locale: fr })
              : "-"
          }
          isLoading={isLoading}
        />
      </div>

      {/* Row 3: Performance + Distribution - Like Composition + Sidebar */}
      <div className="grid grid-cols-1 gap-4 lg:grid-cols-4">
        <div className="col-span-1 lg:col-span-3">
          <PerformanceCard
            initialInvestment={invested}
            currency={currency}
            investmentDate={participation?.investment_date ?? null}
            currentValue={totalValue}
          />
        </div>
        <div className="col-span-1">
          {user && participation && (
            <CapitalDistributionChart
              userCurrency={currency}
              allParticipations={allParticipations}
              currentUserId={user.id}
            />
          )}
        </div>
      </div>

      {/* Row 4: Pending requests alert */}
      <PendingRequestsWidget requests={pendingRequests} />
    </div>
  );
}

export default ShareholderOverviewView;
