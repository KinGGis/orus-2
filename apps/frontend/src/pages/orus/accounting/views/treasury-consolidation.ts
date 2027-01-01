import type { OrusRevolutAccount, OrusRevolutTransaction } from "@/features/orus-integration/types";

export interface RateRequest {
  currency: string;
  date: string;
}

export interface ReferenceQuote {
  rate: number | string;
  rate_date: string;
}

export type RateMap = Record<string, number | null>;

export const rateKey = (currency: string, date: string) => `${currency}:${date}`;

export async function fetchReferenceRates(
  requests: RateRequest[],
  baseCurrency: string,
  fetchQuote: (from: string, to: string, date: string) => Promise<ReferenceQuote | null>,
): Promise<RateMap> {
  const cache = new Map<string, Promise<number | null>>();
  const quote = (from: string, to: string, date: string): Promise<number | null> => {
    if (from === to) return Promise.resolve(1);
    const key = `${from}:${to}:${date}`;
    if (!cache.has(key)) {
      cache.set(key, fetchQuote(from, to, date).then((value) => {
        if (!value) return null;
        const rate = Number(value.rate);
        if (!Number.isFinite(rate) || rate <= 0) throw new Error("Cours de change invalide");
        return rate;
      }));
    }
    return cache.get(key)!;
  };
  const result: RateMap = {};
  const unique = [...new Map(requests.map((request) => [rateKey(request.currency, request.date), request])).values()];
  for (let offset = 0; offset < unique.length; offset += 5) {
    await Promise.all(unique.slice(offset, offset + 5).map(async ({ currency, date }) => {
      let rate = await quote(currency, baseCurrency, date);
      if (rate === null) {
        for (const pivot of ["EUR", "USD"]) {
          if (pivot === currency || pivot === baseCurrency) continue;
          const first = await quote(currency, pivot, date);
          const second = await quote(pivot, baseCurrency, date);
          if (first !== null && second !== null) {
            rate = first * second;
            break;
          }
        }
      }
      result[rateKey(currency, date)] = rate;
    }));
  }
  return result;
}

export function monthEnds(today: string, count = 6): string[] {
  const current = new Date(`${today}T00:00:00Z`);
  return Array.from({ length: count }, (_, index) => {
    const end = new Date(Date.UTC(current.getUTCFullYear(), current.getUTCMonth() - index + 1, 0));
    const day = end.toISOString().slice(0, 10);
    return day > today ? today : day;
  }).reverse();
}

export function balancesMatchHistory(
  accounts: OrusRevolutAccount[],
  transactions: OrusRevolutTransaction[],
): boolean {
  return accounts.every((account) => {
    const balance = Number(account.balance);
    if (account.balance === null || !Number.isFinite(balance)) return false;
    if (transactions.some((tx) => tx.revolut_account_id === account.revolut_account_id
      && tx.state === "completed" && (!tx.completed_at || tx.amount === null || !Number.isFinite(Number(tx.amount))))) {
      return false;
    }
    const history = transactions
      .filter((tx) => tx.revolut_account_id === account.revolut_account_id
        && tx.currency === account.currency && tx.state === "completed" && tx.completed_at)
      .sort((a, b) => b.completed_at!.localeCompare(a.completed_at!));
    if (!history.length) return balance === 0;
    const latest = history[0];
    if (latest.balance_after === null || !Number.isFinite(Number(latest.balance_after))) return false;
    if (history[1]?.completed_at === latest.completed_at) return false;
    return Math.abs(Number(latest.balance_after) - balance) < 0.00000001;
  });
}

export function historicalBalances(
  accounts: OrusRevolutAccount[],
  transactions: OrusRevolutTransaction[],
  date: string,
): CurrencyAmount[] {
  return accounts.map((account) => {
    const later = transactions.filter((tx) => tx.revolut_account_id === account.revolut_account_id
      && tx.currency === account.currency && tx.state === "completed"
      && tx.completed_at && tx.completed_at.slice(0, 10) > date);
    return {
      currency: account.currency,
      amount: Number(account.balance) - later.reduce((sum, tx) => sum + Number(tx.amount), 0),
    };
  });
}

export interface CurrencyAmount {
  currency: string;
  amount: number;
}

export function convertAmounts(
  amounts: CurrencyAmount[],
  date: string,
  baseCurrency: string,
  rates: RateMap,
): number | null {
  let total = 0;
  for (const { currency, amount } of amounts) {
    if (!Number.isFinite(amount)) return null;
    if (amount === 0) continue;
    const rate = currency === baseCurrency ? 1 : rates[rateKey(currency, date)];
    if (rate == null || !Number.isFinite(rate) || rate <= 0) return null;
    total += amount * rate;
  }
  return total;
}
