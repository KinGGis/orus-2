import { orusSupabase } from "./supabase-client";

interface BalanceWarning {
  accountName: string;
  currency: string;
  reason: "unavailable" | "ambiguous" | "mismatch" | "valuation_unavailable";
}

interface RevolutSyncResult {
  success: boolean;
  incomplete?: boolean;
  accounts_synced: number;
  transactions_synced: number;
  balance_warnings: BalanceWarning[];
}

export function formatBalanceWarnings(warnings: BalanceWarning[]): string {
  const reasons = {
    unavailable: "solde indisponible",
    ambiguous: "ordre des transactions incertain",
    mismatch: "solde différent",
    valuation_unavailable: "valorisation en EUR indisponible",
  };
  return warnings.map((w) => `${w.accountName} (${w.currency}) : ${reasons[w.reason]}`).join(", ");
}

export async function syncRevolut(): Promise<RevolutSyncResult> {
  for (let attempt = 0; attempt < 1000; attempt++) {
    const { data, error } = await orusSupabase.functions.invoke<RevolutSyncResult>("revolut-sync");
    if (error) {
      if (error.context instanceof Response) {
        const body: unknown = await error.context.json().catch(() => null);
        if (body && typeof body === "object" && "error" in body && typeof body.error === "string") {
          throw new Error(body.error);
        }
      }
      throw error;
    }
    if (data?.success === false && data.incomplete === true) continue;
    if (!data || data.success !== true || !Array.isArray(data.balance_warnings)) {
      throw new Error("La fonction de synchronisation Revolut n'est pas à jour ou sa réponse est invalide");
    }
    return data;
  }
  throw new Error("Synchronisation Revolut interrompue ; relancez-la pour continuer");
}
