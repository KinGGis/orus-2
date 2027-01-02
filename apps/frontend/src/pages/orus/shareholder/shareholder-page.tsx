/**
 * ShareholderPage - Main shareholder page using SwipablePage layout
 * Matches the Insights page structure with tabs navigation
 */
import { SwipablePage, SwipablePageView } from "@/components/page";
import { Card } from "@wealthfolio/ui/components/ui/card";
import { Skeleton } from "@wealthfolio/ui/components/ui/skeleton";
import { Icons, EmptyPlaceholder } from "@wealthfolio/ui";
import { Suspense, useMemo } from "react";

import {
  useShareholder,
  useOrusAuthWithRole,
  usePermissions,
  useMyDca,
} from "@/features/orus-integration";
import {
  ShareholderOverviewView,
  ShareholderAdminOverviewView,
  ShareholderDocumentsView,
  ShareholderProfileView,
  ShareholderDcaView,
  ShareholderOnboardingView,
  FundRegisterView,
} from "./views";
import { ShareholderAdminPanel } from "./components/shareholder-admin-panel";
import { DcaUnitsCard } from "./components/dca-units-card";
import { DcaInvestorPortal } from "./components/dca-investor-portal";

// Loading skeleton matching insights page style
const DashboardLoader = () => (
  <div className="flex h-full w-full flex-col space-y-4">
    <Card className="p-3 sm:p-3.5">
      <Skeleton className="h-12 w-full" />
    </Card>
    <div className="grid grid-cols-1 gap-4 sm:grid-cols-2 xl:grid-cols-4">
      <Skeleton className="h-32" />
      <Skeleton className="h-32" />
      <Skeleton className="h-32" />
      <Skeleton className="h-32" />
    </div>
    <div className="grid grid-cols-1 gap-4 lg:grid-cols-4">
      <Skeleton className="col-span-3 h-64" />
      <Skeleton className="h-64" />
    </div>
  </div>
);

// Empty state for no participation
function NoParticipationState() {
  return (
    <div className="flex items-center justify-center py-16">
      <EmptyPlaceholder
        icon={<Icons.Wallet className="text-muted-foreground h-10 w-10" />}
        title="Aucune participation"
        description="Vous n'avez pas encore de participation enregistrÃ©e. Contactez l'administrateur pour plus d'informations."
      />
    </div>
  );
}

// DCA programme tab, shown to roles holding the "dca" view permission (admin permission matrix)
const dcaView: SwipablePageView = {
  value: "dca",
  label: "Programme DCA",
  icon: Icons.TrendingUp,
  content: (
    <Suspense fallback={<DashboardLoader />}>
      <ShareholderDcaView />
    </Suspense>
  ),
};

// Fund unit register (initial + DCA holders); its data is served by the "dca"-gated actions
const registerView: SwipablePageView = {
  value: "register",
  label: "Registre",
  icon: Icons.Users,
  content: (
    <Suspense fallback={<DashboardLoader />}>
      <FundRegisterView />
    </Suspense>
  ),
};

// Shareholder onboarding files (DFC-ORUS-007); CEO acts are refused by the server below admin
const onboardingView: SwipablePageView = {
  value: "onboarding",
  label: "Onboarding",
  icon: Icons.User,
  content: (
    <Suspense fallback={<DashboardLoader />}>
      <ShareholderOnboardingView />
    </Suspense>
  ),
};

// User Shareholder Page
function ShareholderUserPage() {
  const { participation, loading, error } = useShareholder();
  const { canView, loading: permissionsLoading } = usePermissions();
  const showDca = !permissionsLoading && canView("dca");
  const { data: myDca } = useMyDca();
  const isSubscriber = !!myDca && (myDca.subscription != null || myDca.lines.length > 0);

  // Define views for SwipablePage
  const views: SwipablePageView[] = useMemo(
    () => [
      {
        value: "overview",
        label: "Vue d'ensemble",
        icon: Icons.PieChart,
        content: (
          <Suspense fallback={<DashboardLoader />}>
            {!participation ? (
              <div className="space-y-4">
                <DcaUnitsCard />
                <NoParticipationState />
              </div>
            ) : (
              <ShareholderOverviewView />
            )}
          </Suspense>
        ),
      },
      {
        value: "documents",
        label: "Documents",
        icon: Icons.FileText,
        content: (
          <Suspense fallback={<DashboardLoader />}>
            {!participation ? <NoParticipationState /> : <ShareholderDocumentsView />}
          </Suspense>
        ),
      },
      {
        value: "profile",
        label: "Mon profil",
        icon: Icons.User,
        content: (
          <Suspense fallback={<DashboardLoader />}>
            {!participation ? <NoParticipationState /> : <ShareholderProfileView />}
          </Suspense>
        ),
      },
      ...(isSubscriber
        ? [
            {
              value: "my-dca",
              label: "Mon programme DCA",
              icon: Icons.Wallet,
              content: <DcaInvestorPortal />,
            },
          ]
        : []),
      ...(showDca ? [registerView, dcaView, onboardingView] : []),
    ],
    [participation, showDca, isSubscriber],
  );

  if (loading) {
    return (
      <div className="p-4">
        <DashboardLoader />
      </div>
    );
  }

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

  return <SwipablePage views={views} defaultView="overview" withPadding={true} />;
}

// Admin Shareholder Page (includes admin panel)
function ShareholderAdminPage() {
  const { loading } = useShareholder();
  const { canView, loading: permissionsLoading } = usePermissions();
  const showDca = !permissionsLoading && canView("dca");

  const views: SwipablePageView[] = useMemo(
    () => [
      {
        value: "overview",
        label: "Vue d'ensemble",
        icon: Icons.PieChart,
        content: (
          <Suspense fallback={<DashboardLoader />}>
            <ShareholderAdminOverviewView />
          </Suspense>
        ),
      },
      {
        value: "documents",
        label: "Documents",
        icon: Icons.FileText,
        content: (
          <Suspense fallback={<DashboardLoader />}>
            <ShareholderDocumentsView />
          </Suspense>
        ),
      },
      {
        value: "profile",
        label: "Mon profil",
        icon: Icons.User,
        content: (
          <Suspense fallback={<DashboardLoader />}>
            <ShareholderProfileView />
          </Suspense>
        ),
      },
      ...(showDca ? [registerView, dcaView, onboardingView] : []),
      {
        value: "admin",
        label: "Administration",
        icon: Icons.Settings,
        content: (
          <Suspense fallback={<DashboardLoader />}>
            <ShareholderAdminPanel />
          </Suspense>
        ),
      },
    ],
    [showDca],
  );

  if (loading) {
    return (
      <div className="p-4">
        <DashboardLoader />
      </div>
    );
  }

  return <SwipablePage views={views} defaultView="overview" withPadding={true} />;
}

// Main entry point - routes based on role
export default function ShareholderPage() {
  const { loading, isAdmin } = useOrusAuthWithRole();

  if (loading) {
    return (
      <div className="p-4">
        <DashboardLoader />
      </div>
    );
  }

  if (isAdmin) {
    return <ShareholderAdminPage />;
  }

  return <ShareholderUserPage />;
}
