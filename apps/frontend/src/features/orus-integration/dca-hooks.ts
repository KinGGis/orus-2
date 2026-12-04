/**
 * DCA programme of the shareholders module.
 * Admin operations go through the server action registry (also exposed to AI
 * agents as dca_* MCP tools); investors read their own units through Supabase RLS.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { orusSupabase } from "./supabase-client";

const API = "/api/v1/dca/actions";

export type DcaArgs = Record<string, unknown>;

export async function dcaAction<T = unknown>(name: string, args: DcaArgs = {}): Promise<T> {
  const response = await fetch(`${API}/${name}`, {
    method: "POST",
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(args),
  });
  if (!response.ok) {
    const body = (await response.text()).trim();
    let message = body && !body.startsWith("<") ? body : `Le serveur a répondu ${response.status}.`;
    try {
      message = (JSON.parse(body) as { message?: string }).message ?? message;
    } catch {
      // plain text error
    }
    throw new Error(message);
  }
  return response.json() as Promise<T>;
}

export function useDcaQuery<T = unknown>(name: string, args: DcaArgs = {}, enabled = true) {
  return useQuery({
    queryKey: ["dca", name, args],
    queryFn: () => dcaAction<T>(name, args),
    enabled,
  });
}

export function useDcaMutation<T = unknown>() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ name, args }: { name: string; args: DcaArgs }) => dcaAction<T>(name, args),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ["dca"] }),
  });
}

export interface MyDcaUnits {
  units: number;
  invested: number;
  price: number | null;
  period: string | null;
  lines: {
    period: string;
    units: number;
    amount_gbp: number | null;
    price: number | null;
    direction: string;
  }[];
}

/** Units of the signed-in shareholder, valued at the latest published closing. */
export function useMyDcaUnits() {
  return useQuery({
    queryKey: ["dca", "my-units"],
    queryFn: async (): Promise<MyDcaUnits> => {
      const {
        data: { user },
      } = await orusSupabase.auth.getUser();
      if (!user) return { units: 0, invested: 0, price: null, period: null, lines: [] };
      const [ledger, closing] = await Promise.all([
        (orusSupabase as any)
          .from("dca_unit_ledger")
          .select("period, units, amount_gbp, price, direction")
          .eq("user_id", user.id)
          .order("period"),
        (orusSupabase as any)
          .from("dca_nav_monthly")
          .select("period, share_value")
          .eq("status", "published")
          .order("period", { ascending: false })
          .limit(1)
          .maybeSingle(),
      ]);
      if (ledger.error) throw ledger.error;
      const lines = (ledger.data ?? []) as MyDcaUnits["lines"];
      const units = lines.reduce((sum, l) => sum + Number(l.units), 0);
      const invested = lines.reduce((sum, l) => sum + Number(l.amount_gbp ?? 0), 0);
      return {
        units,
        invested,
        price: closing.data?.share_value != null ? Number(closing.data.share_value) : null,
        period: closing.data?.period ?? null,
        lines,
      };
    },
  });
}
