/**
 * DcaUnitsCard - DCA programme units of the signed-in shareholder,
 * shown apart from their share participation.
 */
import { Card } from "@wealthfolio/ui/components/ui/card";
import { Skeleton } from "@wealthfolio/ui/components/ui/skeleton";

import { useMyDcaUnits } from "@/features/orus-integration";

const fmt = (value: number, digits = 2) =>
  value.toLocaleString("fr-FR", { minimumFractionDigits: digits, maximumFractionDigits: digits });

export function DcaUnitsCard() {
  const { data, isLoading } = useMyDcaUnits();

  if (isLoading) return <Skeleton className="h-20 w-full" />;
  if (!data || data.lines.length === 0) return null;

  const value = data.price != null ? data.units * data.price : null;
  return (
    <Card className="p-3 sm:p-3.5">
      <div className="flex items-center justify-between gap-3">
        <div className="min-w-0">
          <p className="text-muted-foreground text-xs font-medium uppercase tracking-wider">
            Programme DCA
          </p>
          <p className="text-foreground mt-0.5 text-xl font-bold tracking-tight sm:text-2xl">
            {value != null ? `£${fmt(value)}` : "—"}
          </p>
          <p className="text-muted-foreground text-xs">
            {data.period
              ? `Valeur à la clôture ${data.period.slice(0, 7)}`
              : "Aucune clôture publiée"}
          </p>
        </div>
        <div className="shrink-0 text-right">
          <p className="text-foreground text-sm font-medium">{fmt(data.units, 6)} parts</p>
          <p className="text-muted-foreground text-xs">
            Investi £{fmt(data.invested)}
            {data.price != null && ` · part £${fmt(data.price)}`}
          </p>
        </div>
      </div>
    </Card>
  );
}
