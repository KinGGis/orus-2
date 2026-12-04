/**
 * DCA programme of the shareholders module.
 * Admin operations go through the server action registry (also exposed to AI
 * agents as dca_* MCP tools); investors read their own position through /dca/me.
 */
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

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
    amountGbp: number | null;
    price: number | null;
    direction: string;
  }[];
}

/** Units of the signed-in shareholder, valued at the latest published closing. */
export function useMyDcaUnits() {
  return useQuery({
    queryKey: ["dca", "my-units"],
    queryFn: async (): Promise<MyDcaUnits> => {
      const response = await fetch("/api/v1/dca/me", { credentials: "same-origin" });
      if (!response.ok) throw new Error(`Le serveur a répondu ${response.status}.`);
      const data = (await response.json()) as MyDcaUnits;
      return {
        units: Number(data.units),
        invested: Number(data.invested),
        price: data.price != null ? Number(data.price) : null,
        period: data.period,
        lines: data.lines,
      };
    },
  });
}
