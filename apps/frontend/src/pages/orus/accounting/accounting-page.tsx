/**
 * AccountingPage - Main accounting page using SwipablePage layout
 * Tabs: Trésorerie, Comptabilité, plus the fund-wide Clôtures and Charges & flux (dca permission)
 */
import { SwipablePage, SwipablePageView } from "@/components/page";
import { usePermissions } from "@/features/orus-integration";
import { Card } from "@wealthfolio/ui/components/ui/card";
import { Skeleton } from "@wealthfolio/ui/components/ui/skeleton";
import { Icons } from "@wealthfolio/ui";
import { Suspense, useMemo } from "react";

import { FundChargesView, FundClosingsView } from "../shareholder/views";
import { AccountingTreasuryView, AccountingTransactionsView, AccountingOverviewView } from "./views";

// Loading skeleton
const DashboardLoader = () => (
  <div className="flex h-full w-full flex-col space-y-4">
    <Card className="p-3 sm:p-3.5">
      <Skeleton className="h-12 w-full" />
    </Card>
    <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-4">
      <Skeleton className="h-24" />
      <Skeleton className="h-24" />
      <Skeleton className="h-24" />
      <Skeleton className="h-24" />
    </div>
    <div className="grid grid-cols-1 gap-4 lg:grid-cols-2">
      <Skeleton className="h-48" />
      <Skeleton className="h-48" />
    </div>
  </div>
);

export default function AccountingPage() {
  const { canView, loading: permissionsLoading } = usePermissions();
  // Fund closings and charges are served by the "dca"-gated server actions
  const showFundViews = !permissionsLoading && canView("dca");

  const views: SwipablePageView[] = useMemo(
    () => [
      {
        value: "treasury",
        label: "Trésorerie",
        icon: Icons.Wallet,
        content: (
          <Suspense fallback={<DashboardLoader />}>
            <AccountingTreasuryView />
          </Suspense>
        ),
      },
      {
        value: "transactions",
        label: "Transactions",
        icon: Icons.ArrowRightLeft,
        content: (
          <Suspense fallback={<DashboardLoader />}>
            <AccountingTransactionsView />
          </Suspense>
        ),
      },
      {
        value: "accounting",
        label: "Comptabilité",
        icon: Icons.FileText,
        content: (
          <Suspense fallback={<DashboardLoader />}>
            <AccountingOverviewView />
          </Suspense>
        ),
      },
      ...(showFundViews
        ? [
            {
              value: "closings",
              label: "Clôtures",
              icon: Icons.Calendar,
              content: (
                <Suspense fallback={<DashboardLoader />}>
                  <FundClosingsView />
                </Suspense>
              ),
            },
            {
              value: "charges",
              label: "Charges & flux",
              icon: Icons.Receipt,
              content: (
                <Suspense fallback={<DashboardLoader />}>
                  <FundChargesView />
                </Suspense>
              ),
            },
          ]
        : []),
    ],
    [showFundViews],
  );

  return <SwipablePage views={views} defaultView="treasury" withPadding={true} />;
}
