import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { AccountingTreasuryView } from "./accounting-treasury-view";

const state = vi.hoisted(() => ({ currency: "EUR", missingRate: false }));
vi.mock("@/lib/settings-provider", () => ({
  useSettingsContext: () => ({ settings: { baseCurrency: state.currency }, isLoading: false, isError: false }),
}));
vi.mock("@/features/orus-integration/supabase-client", () => ({
  orusReferenceRates: {
    rpc: async (_name: string, args: { p_from: string; p_to: string; p_date: string }) => ({
      data: state.missingRate ? [] : [{
        rate: args.p_from === "GBP" && args.p_to === "EUR" ? 1.2 : 1,
        rate_date: args.p_date,
      }],
      error: null,
    }),
  },
}));
vi.mock("@/features/orus-integration", () => ({
  useOrusRevolutAccounts: () => ({ data: [
    { revolut_account_id: "eur", name: "Main", state: "active", currency: "EUR", balance: 100 },
    { revolut_account_id: "gbp", name: "Main", state: "active", currency: "GBP", balance: 10 },
    { revolut_account_id: "usd", name: "Main", state: "active", currency: "USD", balance: 0 },
    { revolut_account_id: "link", name: "LINK", state: "active", currency: "LINK", balance: 1.51059707 },
  ], isLoading: false }),
  useOrusRevolutTransactions: () => ({ data: [
    { revolut_account_id: "eur", currency: "EUR", amount: 100, balance_after: 100, completed_at: "2026-12-01T10:00:00Z", state: "completed" },
    { revolut_account_id: "eur", currency: "EUR", amount: 0, balance_after: 20, completed_at: "2026-10-01T09:00:00Z", state: "completed" },
    { revolut_account_id: "eur", currency: "EUR", amount: 0, balance_after: null, completed_at: "2026-10-01T10:00:00Z", state: "completed" },
    { revolut_account_id: "eur", currency: "EUR", amount: 0, balance_after: 30, completed_at: "2026-11-01T10:00:00Z", state: "completed" },
    { revolut_account_id: "eur", currency: "EUR", amount: 0, balance_after: 40, completed_at: "2026-11-01T10:00:00Z", state: "completed" },
    { revolut_account_id: "gbp", currency: "GBP", amount: -5, balance_after: -5, completed_at: "2026-12-02T10:00:00Z", state: "completed" },
    { revolut_account_id: "link", currency: "LINK", amount: 1, balance_after: 1, completed_at: "2026-12-03T10:00:00Z", state: "completed" },
  ], isLoading: false }),
  useRevolutConnection: () => ({ data: {}, isLoading: false }),
  useRevolutSync: () => ({ syncData: { mutate: vi.fn(), isPending: false } }),
}));

vi.mock("recharts", () => {
  const Container = ({ children }: { children?: React.ReactNode }) => <div>{children}</div>;
  const Chart = ({ data }: { data?: unknown }) => <div data-testid="chart-data">{JSON.stringify(data)}</div>;
  return {
    PieChart: Container, Pie: Container, Cell: Container, ResponsiveContainer: Container,
    BarChart: Chart, Bar: Container, XAxis: Container, YAxis: Container, CartesianGrid: Container,
    Tooltip: Container, Legend: Container, AreaChart: Chart, Area: Container,
  };
});

describe("treasury balances", () => {
  const renderView = () => render(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
    <AccountingTreasuryView />
  </QueryClientProvider>);

  it("shows all fiat currencies including zero, with crypto separated", () => {
    renderView();
    expect(screen.getByText("Euro")).toBeInTheDocument();
    expect(screen.getByText("British Pound")).toBeInTheDocument();
    expect(screen.getByText("US Dollar")).toBeInTheDocument();
    expect(screen.getByText(/LINK : 1,51059707/)).toBeInTheDocument();
    expect(screen.getByText("Crypto et autres actifs Revolut")).toBeInTheDocument();
    expect(within(screen.getByLabelText("Analyse par compte")).queryByText(/LINK/)).not.toBeInTheDocument();
    expect(screen.getByText("Soldes affichés par devise ; total multidevise non calculé.")).toBeInTheDocument();
  });

  it("charts only the selected account and retains negative balances", () => {
    renderView();
    let charts = screen.getAllByTestId("chart-data");
    expect(charts[0]).toHaveTextContent('"inflows":100');
    expect(charts[1]).toHaveTextContent('"balance":100');
    expect(charts[1]).not.toHaveTextContent('"balance":20');
    expect(charts[1]).not.toHaveTextContent('"balance":30');
    expect(charts[1]).not.toHaveTextContent('"balance":40');
    fireEvent.change(screen.getByLabelText("Analyse par compte"), { target: { value: "gbp" } });
    charts = screen.getAllByTestId("chart-data");
    expect(charts[0]).toHaveTextContent('"outflows":5');
    expect(charts[0]).toHaveTextContent('"inflows":0');
    expect(charts[1]).toHaveTextContent('"balance":-5');
  });

  it("uses the application currency and warns when historic balances disagree", async () => {
    state.currency = "EUR";
    state.missingRate = false;
    renderView();
    const heading = await screen.findByText("Soldes synchronisés, valorisés au " + new Date().toISOString().slice(0, 10));
    expect(heading.parentElement).toHaveTextContent("112");
    expect(screen.getByText("Analyse consolidée (EUR)")).toBeInTheDocument();
    expect(screen.getByText(/Historique consolidé indisponible/)).toBeInTheDocument();
  });

  it("recalculates the consolidated total when the app currency changes", async () => {
    state.currency = "EUR";
    state.missingRate = false;
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    const view = render(<QueryClientProvider client={client}><AccountingTreasuryView /></QueryClientProvider>);
    const title = "Soldes synchronisés, valorisés au " + new Date().toISOString().slice(0, 10);
    expect((await screen.findByText(title)).parentElement).toHaveTextContent("112");
    state.currency = "USD";
    view.rerender(<QueryClientProvider client={client}><AccountingTreasuryView /></QueryClientProvider>);
    expect(await screen.findByText("Analyse consolidée (USD)")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByText(title).parentElement).toHaveTextContent("110"));
    state.currency = "EUR";
  });

  it("does not display a partial consolidated total when a rate is missing", async () => {
    state.currency = "EUR";
    state.missingRate = true;
    renderView();
    expect(await screen.findByText(/Solde consolidé indisponible : un solde ou un cours de change manque/)).toBeInTheDocument();
    state.missingRate = false;
  });
});
