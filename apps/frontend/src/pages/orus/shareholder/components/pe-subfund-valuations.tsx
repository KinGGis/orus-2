import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { Button } from "@wealthfolio/ui/components/ui/button";
import { Input } from "@wealthfolio/ui/components/ui/input";
import { Label } from "@wealthfolio/ui/components/ui/label";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@wealthfolio/ui/components/ui/table";
import { orusSupabase } from "@/features/orus-integration";

interface PeValuation {
  id: string;
  valuation_date: string;
  value_gbp: number;
  notes: string | null;
}

const gbp = (value: number) =>
  new Intl.NumberFormat("fr-FR", { style: "currency", currency: "GBP" }).format(value);

/**
 * Dated valuations of the private equity sub-fund (the startup stake of the
 * initial shareholders). The latest one sets every participation's unit value.
 */
export function PeSubfundValuations({ totalShares }: { totalShares: number }) {
  const queryClient = useQueryClient();
  const [date, setDate] = useState(new Date().toISOString().slice(0, 10));
  const [value, setValue] = useState("");
  const [notes, setNotes] = useState("");

  const valuations = useQuery({
    queryKey: ["orus", "pe_subfund_valuations"],
    queryFn: async () => {
      const { data, error } = await (orusSupabase as any)
        .from("pe_subfund_valuations")
        .select("id, valuation_date, value_gbp, notes")
        .order("valuation_date", { ascending: false });
      if (error) throw error;
      return data as PeValuation[];
    },
  });

  const record = useMutation({
    mutationFn: async () => {
      const { error } = await (orusSupabase as any)
        .from("pe_subfund_valuations")
        .upsert(
          { valuation_date: date, value_gbp: Number(value), notes: notes || null },
          { onConflict: "valuation_date" },
        );
      if (error) throw error;
    },
    onSuccess: () => {
      toast.success("Valorisation du sous-fonds PE enregistrée");
      setValue("");
      setNotes("");
      queryClient.invalidateQueries({ queryKey: ["orus"] });
    },
    onError: (error: Error) => toast.error(`Échec de l'enregistrement : ${error.message}`),
  });

  const amount = Number(value);
  const valid = value !== "" && Number.isFinite(amount) && amount >= 0 && date !== "";

  return (
    <div className="space-y-3 rounded-md border p-4">
      <div>
        <p className="font-medium">Sous-fonds private equity</p>
        <p className="text-muted-foreground text-sm">
          Participation dans la startup détenue par les actionnaires initiaux ({totalShares} parts).
          La dernière valorisation fixe la valeur de chaque part : valorisation / {totalShares}.
        </p>
      </div>
      <div className="grid gap-3 sm:grid-cols-[10rem_10rem_1fr_auto] sm:items-end">
        <div className="space-y-1">
          <Label htmlFor="pe-date">Date</Label>
          <Input id="pe-date" type="date" value={date} onChange={(e) => setDate(e.target.value)} />
        </div>
        <div className="space-y-1">
          <Label htmlFor="pe-value">Valorisation (GBP)</Label>
          <Input
            id="pe-value"
            type="number"
            min="0"
            step="any"
            value={value}
            onChange={(e) => setValue(e.target.value)}
          />
        </div>
        <div className="space-y-1">
          <Label htmlFor="pe-notes">Source / commentaire</Label>
          <Input id="pe-notes" value={notes} onChange={(e) => setNotes(e.target.value)} />
        </div>
        <Button
          onClick={() => record.mutate()}
          disabled={!valid || totalShares <= 0 || record.isPending}
        >
          Enregistrer
        </Button>
      </div>
      {valid && totalShares > 0 && (
        <p className="text-muted-foreground text-xs">
          Valeur par part : {gbp(amount / totalShares)}
        </p>
      )}
      {valuations.error ? (
        <p className="text-destructive text-sm">
          Historique indisponible : {(valuations.error as Error).message}
        </p>
      ) : (
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Date</TableHead>
              <TableHead className="text-right">Valorisation</TableHead>
              <TableHead className="text-right">Valeur par part</TableHead>
              <TableHead>Source</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {(valuations.data ?? []).length === 0 && (
              <TableRow>
                <TableCell colSpan={4} className="text-muted-foreground text-center">
                  {valuations.isLoading ? "Chargement..." : "Aucune valorisation saisie"}
                </TableCell>
              </TableRow>
            )}
            {(valuations.data ?? []).map((v) => (
              <TableRow key={v.id}>
                <TableCell>{new Date(v.valuation_date).toLocaleDateString("fr-FR")}</TableCell>
                <TableCell className="text-right">{gbp(Number(v.value_gbp))}</TableCell>
                <TableCell className="text-right">
                  {totalShares > 0 ? gbp(Number(v.value_gbp) / totalShares) : "—"}
                </TableCell>
                <TableCell className="text-xs">{v.notes ?? ""}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
    </div>
  );
}
