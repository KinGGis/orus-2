import { describe, expect, it, vi } from "vitest";
import type { OrusRevolutAccount, OrusRevolutTransaction } from "@/features/orus-integration/types";
import { balancesMatchHistory, convertAmounts, fetchReferenceRates, historicalBalances, monthEnds } from "./treasury-consolidation";

describe("treasury consolidation", () => {
  it("uses dated direct and triangulated rates and deduplicates requests", async () => {
    const fetch = vi.fn(async (from: string, to: string, date: string) => {
      const rate = ({ "GBP:EUR": 1.2, "EUR:USD": 1.1 } as Record<string, number>)[`${from}:${to}`];
      return rate ? { rate, rate_date: date } : null;
    });
    const date = "2026-12-31";
    const rates = await fetchReferenceRates([{ currency: "GBP", date }, { currency: "GBP", date }], "USD", fetch);
    expect(rates["GBP:2026-12-31"]).toBeCloseTo(1.32);
    expect(fetch).toHaveBeenCalledTimes(3);
    expect(convertAmounts([{ currency: "GBP", amount: 10 }, { currency: "USD", amount: 2 }], date, "USD", rates)).toBeCloseTo(15.2);
    expect(convertAmounts([{ currency: "EUR", amount: 1 }], date, "USD", rates)).toBeNull();
  });

  it("does not invent missing or invalid rates", async () => {
    const date = "2026-12-31";
    const rates = await fetchReferenceRates([{ currency: "GBP", date }], "EUR", async () => null);
    expect(convertAmounts([{ currency: "GBP", amount: 1 }], date, "EUR", rates)).toBeNull();
    await expect(fetchReferenceRates([{ currency: "GBP", date }], "EUR", async () => ({ rate: 0, rate_date: date }))).rejects.toThrow("Cours de change invalide");
  });

  it("limits simultaneous upstream quote requests", async () => {
    let active = 0;
    let maxActive = 0;
    const requests = Array.from({ length: 13 }, (_, index) => ({ currency: `C${index}`, date: "2026-12-31" }));
    await fetchReferenceRates(requests, "EUR", async (_from, _to, date) => {
      active++;
      maxActive = Math.max(maxActive, active);
      await new Promise((resolve) => setTimeout(resolve, 1));
      active--;
      return { rate: 1, rate_date: date };
    });
    expect(maxActive).toBeLessThanOrEqual(5);
  });

  it("reconstructs past account balances only when the latest balance matches", () => {
    const accounts = [{ revolut_account_id: "a", currency: "GBP", balance: 12 }] as OrusRevolutAccount[];
    const transactions = [
      { revolut_account_id: "a", currency: "GBP", amount: 2, balance_after: 12, state: "completed", completed_at: "2027-01-01T10:00:00Z" },
      { revolut_account_id: "a", currency: "GBP", amount: 10, balance_after: 10, state: "completed", completed_at: "2026-12-01T10:00:00Z" },
    ] as OrusRevolutTransaction[];
    expect(balancesMatchHistory(accounts, transactions)).toBe(true);
    expect(historicalBalances(accounts, transactions, "2026-12-31")).toEqual([{ currency: "GBP", amount: 10 }]);
    expect(balancesMatchHistory([{ ...accounts[0], balance: 11 }], transactions)).toBe(false);
    expect(monthEnds("2027-01-01", 2)).toEqual(["2026-12-31", "2027-01-01"]);
  });
});
