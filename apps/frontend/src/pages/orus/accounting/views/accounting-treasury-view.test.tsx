import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { AccountingTreasuryView } from "./accounting-treasury-view";

vi.mock("@/features/orus-integration", () => ({
  useOrusRevolutAccounts: () => ({ data: [
    { currency: "EUR", balance: 100 },
    { currency: "GBP", balance: 10 },
    { currency: "LINK", balance: 1.5 },
  ], isLoading: false }),
  useOrusRevolutTransactions: () => ({ data: [], isLoading: false }),
  useRevolutConnection: () => ({ data: {}, isLoading: false }),
  useRevolutSync: () => ({ syncData: { mutate: vi.fn(), isPending: false } }),
}));

describe("treasury balances", () => {
  it("shows currencies separately rather than presenting their sum as euros", () => {
    render(<AccountingTreasuryView />);
    expect(screen.getByText("Soldes affichés par devise ; total multidevise non calculé.")).toBeInTheDocument();
    expect(screen.getByText("Euro")).toBeInTheDocument();
    expect(screen.getByText("British Pound")).toBeInTheDocument();
    expect(screen.getByText("LINK")).toBeInTheDocument();
    expect(screen.queryByText("Répartition par devise")).not.toBeInTheDocument();
    expect(screen.queryByText(/Runway:/)).not.toBeInTheDocument();
  });
});
