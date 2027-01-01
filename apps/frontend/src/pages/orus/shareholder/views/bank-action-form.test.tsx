import React from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ActionButton, CHARGE_FIELDS, PAYMENT_FIELDS } from "./shareholder-dca-view";

const mutate = vi.fn();
const transactions = [
  { id: "debit", revolut_transaction_id: "tx-1", revolut_leg_id: "leg", state: "completed",
    amount: -68.5, currency: "EUR", completed_at: "2026-12-30T23:30:00Z",
    merchant_name: "Gloom", description: null },
  { id: "credit", revolut_transaction_id: "tx-2", revolut_leg_id: "leg", state: "completed",
    amount: 25, currency: "GBP", completed_at: "2026-12-31T12:00:00Z",
    merchant_name: null, description: "Paiement" },
  { id: "debit2", revolut_transaction_id: "tx-3", revolut_leg_id: "leg", state: "completed",
    amount: -7, currency: "USD", completed_at: "2026-12-31T10:00:00Z",
    merchant_name: null, description: "Autre charge" },
];

vi.mock("@/features/orus-integration", () => ({
  useOrusRevolutTransactions: () => ({ data: transactions, isLoading: false }),
  useDcaQuery: (name: string, args: { transactionId?: string }) => ({
    data: name === "get_bank_reference_rate"
      ? args.transactionId === "debit2"
        ? { rate: null, rateDate: null }
        : { rate: args.transactionId === "debit" ? "0.85" : "1", rateDate: "2026-12-30" }
      : [],
    isLoading: false,
  }),
  useDcaMutation: () => ({ mutate, isPending: false }),
  dcaAction: vi.fn(),
}));

vi.mock("@wealthfolio/ui/components/ui/use-toast", () => ({
  useToast: () => ({ toast: vi.fn() }),
}));

vi.mock("@wealthfolio/ui/components/ui/dialog", () => ({
  Dialog: ({ children, open }: { children: React.ReactNode; open: boolean }) => open ? <div>{children}</div> : null,
  DialogContent: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  DialogDescription: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  DialogFooter: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  DialogHeader: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
  DialogTitle: ({ children }: { children: React.ReactNode }) => <div>{children}</div>,
}));

vi.mock("@wealthfolio/ui/components/ui/select", () => ({
  Select: ({ children, value, onValueChange, disabled }: {
    children: React.ReactNode; value: string; onValueChange: (value: string) => void; disabled?: boolean;
  }) => <select value={value} disabled={disabled} onChange={(event) => onValueChange(event.target.value)}>{children}</select>,
  SelectContent: ({ children }: { children: React.ReactNode }) => <>{children}</>,
  SelectItem: ({ children, value }: { children: React.ReactNode; value: string }) => <option value={value}>{children}</option>,
  SelectTrigger: () => null,
  SelectValue: () => null,
}));

describe("bank-backed action forms", () => {
  it("locks charge fields to the selected bank transaction and supplies the daily rate", () => {
    render(<ActionButton label="Créer" title="Charge" action="record_charge" fields={CHARGE_FIELDS} />);
    fireEvent.click(screen.getByText("Créer"));
    fireEvent.change(screen.getAllByRole("combobox")[0], { target: { value: "debit" } });

    expect(screen.getByDisplayValue("68.5")).toHaveAttribute("readonly");
    expect(screen.getByDisplayValue("2026-12-30")).toHaveAttribute("readonly");
    expect(screen.getByDisplayValue("2026-12")).toHaveAttribute("readonly");
    expect(screen.getByDisplayValue("Gloom")).toHaveAttribute("readonly");
    expect(screen.getByDisplayValue("EUR")).toHaveAttribute("readonly");
    expect(screen.getByDisplayValue("0.85")).toBeInTheDocument();

    fireEvent.click(screen.getByText("Valider"));
    expect(mutate).toHaveBeenCalledWith(
      expect.objectContaining({ name: "record_charge", args: expect.objectContaining({
        transactionId: "debit", amount: 68.5, currency: "EUR", chargeDate: "2026-12-30",
        period: "2026-12", label: "Gloom", fxRate: 0.85,
      }) }),
      expect.any(Object),
    );
  });

  it("populates locked payment fields when opened from a fixed transaction", () => {
    render(<ActionButton label="Paiement" title="Paiement" action="record_payment"
      fixed={{ transactionId: "credit" }} fields={PAYMENT_FIELDS.filter((field) => field.name !== "transactionId")} />);
    fireEvent.click(screen.getByText("Paiement"));
    expect(screen.getByDisplayValue("25")).toHaveAttribute("readonly");
    expect(screen.getByDisplayValue("2026-12-31")).toHaveAttribute("readonly");
    expect(screen.getByDisplayValue("GBP")).toHaveAttribute("readonly");
  });

  it("clears a manually entered rate when switching to a transaction without a quote", () => {
    render(<ActionButton label="Créer" title="Charge" action="record_charge" fields={CHARGE_FIELDS} />);
    fireEvent.click(screen.getByText("Créer"));
    fireEvent.change(screen.getAllByRole("combobox")[0], { target: { value: "debit" } });
    fireEvent.change(screen.getByDisplayValue("0.85"), { target: { value: "0.9" } });
    fireEvent.change(screen.getAllByRole("combobox")[0], { target: { value: "debit2" } });
    expect(screen.queryByDisplayValue("0.9")).not.toBeInTheDocument();
    expect(screen.getByText("Aucun taux récent disponible : saisissez-le manuellement.")).toBeInTheDocument();
    expect(screen.getByDisplayValue("7")).toHaveAttribute("readonly");
  });
});
