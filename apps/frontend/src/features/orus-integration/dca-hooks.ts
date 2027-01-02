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

export interface MyDcaPreferences {
  language: "fr" | "en";
  notification_frequency: "monthly" | "quarterly" | "none";
  channel_email: boolean;
  channel_sms: boolean;
  document_delivery: "email" | "portal";
}

export interface MyDcaDocument {
  id: string;
  documentType: "nav_closing" | "statement" | "other";
  period: string | null;
  title: string;
  reference: string | null;
  fileName: string;
  sizeBytes: number;
  createdAt: string;
}

export interface MyDcaSupportRequest {
  id: string;
  subject: string;
  message: string;
  status: "open" | "answered" | "closed";
  response: string | null;
  responded_at: string | null;
  created_at: string;
}

export interface MyDcaScenario {
  name: string;
  monthlyReturnPct: number;
  priceEnd: number;
  value: number;
}

/** Investor portal of the signed-in shareholder (DFC-DCA-002 §3.1), from /dca/me. */
export interface MyDca {
  units: number;
  invested: number;
  price: number | null;
  period: string | null;
  subscription: Record<string, unknown> | null;
  lines: {
    period: string;
    units: number;
    amountGbp: number | null;
    price: number | null;
    direction: string;
  }[];
  payments: {
    period: string | null;
    valueDate: string | null;
    amount: number | null;
    currency: string | null;
    amountGbp: number | null;
    price: number | null;
    units: number | null;
    status: string;
  }[];
  closings: {
    period: string;
    closingDate: string | null;
    price: number | null;
    returnPct: number | null;
    documentReference: string | null;
  }[];
  fundSharePct: number | null;
  /** DCA units outstanding at the latest published closing. */
  fundUnits: number | null;
  lockupEnd: string | null;
  conversionDate: string | null;
  projection: { computedAt: string; lastMonth: string; scenarios: MyDcaScenario[] } | null;
  documents: MyDcaDocument[];
  preferences: MyDcaPreferences;
  email: string | null;
  supportRequests: MyDcaSupportRequest[];
  faq: { id: string; question: string; answer: string }[];
  certified: boolean;
}

const optionalNumber = (value: unknown) => (value != null ? Number(value) : null);

async function readError(response: Response): Promise<Error> {
  const body = (await response.text()).trim();
  let message = body && !body.startsWith("<") ? body : `Le serveur a répondu ${response.status}.`;
  try {
    message = (JSON.parse(body) as { message?: string }).message ?? message;
  } catch {
    // plain text error
  }
  return new Error(message);
}

/** The signed-in shareholder's DCA position and portal, valued at the latest published closing. */
export function useMyDca() {
  return useQuery({
    queryKey: ["dca", "me"],
    queryFn: async (): Promise<MyDca> => {
      const response = await fetch("/api/v1/dca/me", { credentials: "same-origin" });
      if (!response.ok) throw await readError(response);
      const data = (await response.json()) as MyDca;
      return {
        ...data,
        units: Number(data.units),
        invested: Number(data.invested),
        price: optionalNumber(data.price),
        fundSharePct: optionalNumber(data.fundSharePct),
        fundUnits: optionalNumber(data.fundUnits),
        lines: data.lines ?? [],
        payments: data.payments ?? [],
        closings: data.closings ?? [],
        documents: data.documents ?? [],
        supportRequests: data.supportRequests ?? [],
        faq: data.faq ?? [],
      };
    },
  });
}

async function sendMine(path: string, method: "PUT" | "POST", body: unknown) {
  const response = await fetch(`/api/v1/dca/me/${path}`, {
    method,
    credentials: "same-origin",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (!response.ok) throw await readError(response);
  return response.json() as Promise<unknown>;
}

export function useUpdateMyDcaPreferences() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (preferences: Partial<Record<string, unknown>>) =>
      sendMine("preferences", "PUT", preferences),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ["dca", "me"] }),
  });
}

export function useSendDcaSupportRequest() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (request: { subject: string; message: string }) =>
      sendMine("support", "POST", request),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ["dca", "me"] }),
  });
}

/** Downloads a programme document (refused without a valid certification). */
export async function downloadMyDcaDocument(document: MyDcaDocument) {
  const response = await fetch(`/api/v1/dca/me/documents/${document.id}`, {
    credentials: "same-origin",
  });
  if (!response.ok) throw await readError(response);
  const url = URL.createObjectURL(await response.blob());
  const link = window.document.createElement("a");
  link.href = url;
  link.download = document.fileName;
  link.click();
  setTimeout(() => URL.revokeObjectURL(url), 1000);
}
