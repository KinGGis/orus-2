import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { AccountingTreasuryView } from "./accounting-treasury-view";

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
  it("shows all fiat currencies including zero, with crypto separated", () => {
    render(<AccountingTreasuryView />);
    expect(screen.getByText("Euro")).toBeInTheDocument();
    expect(screen.getByText("British Pound")).toBeInTheDocument();
    expect(screen.getByText("US Dollar")).toBeInTheDocument();
    expect(screen.getByText(/LINK : 1,51059707/)).toBeInTheDocument();
    expect(screen.getByText("Crypto et autres actifs Revolut")).toBeInTheDocument();
    expect(within(screen.getByLabelText("Analyse par compte")).queryByText(/LINK/)).not.toBeInTheDocument();
    expect(screen.getByText("Soldes affichés par devise ; total multidevise non calculé.")).toBeInTheDocument();
  });

  it("charts only the selected account and retains negative balances", () => {
    render(<AccountingTreasuryView />);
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
});
