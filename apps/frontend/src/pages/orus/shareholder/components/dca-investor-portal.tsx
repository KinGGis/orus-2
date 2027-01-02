/**
 * DcaInvestorPortal - DCA programme portal of the signed-in subscriber
 * (DFC-DCA-002 §3.1): position, payments, NAV closings, projection,
 * preferences and support. Only the subscriber's own data is served.
 */
import { useState, type ReactNode } from "react";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@wealthfolio/ui/components/ui/card";
import { Badge } from "@wealthfolio/ui/components/ui/badge";
import { Button } from "@wealthfolio/ui/components/ui/button";
import { Label } from "@wealthfolio/ui/components/ui/label";
import { Skeleton } from "@wealthfolio/ui/components/ui/skeleton";
import { Switch } from "@wealthfolio/ui/components/ui/switch";
import { Textarea } from "@wealthfolio/ui/components/ui/textarea";
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@wealthfolio/ui/components/ui/select";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@wealthfolio/ui/components/ui/table";
import { useToast } from "@wealthfolio/ui/components/ui/use-toast";
import { Icons } from "@wealthfolio/ui";

import {
  downloadMyDcaDocument,
  useMyDca,
  useSendDcaSupportRequest,
  useUpdateMyDcaPreferences,
  type MyDcaDocument,
  type MyDcaPreferences,
} from "@/features/orus-integration";

const num = (value: number | null | undefined, digits = 2) =>
  value == null || !Number.isFinite(Number(value))
    ? "—"
    : Number(value).toLocaleString("fr-FR", {
        minimumFractionDigits: digits,
        maximumFractionDigits: digits,
      });
const gbp = (value: number | null | undefined) => (value == null ? "—" : `£${num(value)}`);
const day = (value: string | null | undefined) =>
  value ? new Date(value).toLocaleDateString("fr-FR") : "—";
const monthLabel = (value: string | null | undefined) =>
  value
    ? new Date(`${value.slice(0, 7)}-01T00:00:00`).toLocaleDateString("fr-FR", {
        month: "long",
        year: "numeric",
      })
    : "—";

const SUBJECTS: Record<string, string> = {
  payment_not_credited: "Versement non crédité",
  portal_access: "Accès au portail",
  general: "Question générale",
  other: "Autre",
};
const REQUEST_STATUS: Record<string, string> = {
  open: "En attente",
  answered: "Répondu",
  closed: "Clôturé",
};
const DOCUMENT_TYPES: Record<string, string> = {
  nav_closing: "Arrêté de NAV",
  statement: "Relevé",
  other: "Document",
};

function Section({
  title,
  description,
  children,
}: {
  title: string;
  description?: string;
  children: ReactNode;
}) {
  return (
    <Card>
      <CardHeader>
        <CardTitle className="text-base">{title}</CardTitle>
        {description && <CardDescription>{description}</CardDescription>}
      </CardHeader>
      <CardContent className="overflow-x-auto">{children}</CardContent>
    </Card>
  );
}

function Kpi({ label, value, hint }: { label: string; value: ReactNode; hint?: ReactNode }) {
  return (
    <Card className="p-3">
      <p className="text-muted-foreground text-xs font-medium uppercase tracking-wider">{label}</p>
      <p className="mt-1 text-lg font-semibold">{value}</p>
      {hint && <p className="text-muted-foreground text-xs">{hint}</p>}
    </Card>
  );
}

function DocumentButton({ document }: { document: MyDcaDocument }) {
  const { toast } = useToast();
  const [pending, setPending] = useState(false);
  return (
    <Button
      size="sm"
      variant="outline"
      disabled={pending}
      onClick={() => {
        setPending(true);
        downloadMyDcaDocument(document)
          .catch((e: Error) =>
            toast({
              title: "Téléchargement refusé",
              description: e.message,
              variant: "destructive",
            }),
          )
          .finally(() => setPending(false));
      }}
    >
      <Icons.Download className="mr-1 h-4 w-4" />
      PDF
    </Button>
  );
}

function PreferencesForm({ initial }: { initial: MyDcaPreferences }) {
  const [prefs, setPrefs] = useState(initial);
  const mutation = useUpdateMyDcaPreferences();
  const { toast } = useToast();

  const set = <K extends keyof MyDcaPreferences>(key: K, value: MyDcaPreferences[K]) =>
    setPrefs((prev) => ({ ...prev, [key]: value }));

  const save = () =>
    mutation.mutate(
      {
        language: prefs.language,
        notificationFrequency: prefs.notification_frequency,
        channelEmail: prefs.channel_email,
        channelSms: prefs.channel_sms,
        documentDelivery: prefs.document_delivery,
      },
      {
        onSuccess: () => toast({ title: "Préférences enregistrées" }),
        onError: (e) =>
          toast({ title: "Refusé", description: (e as Error).message, variant: "destructive" }),
      },
    );

  const choice = <K extends keyof MyDcaPreferences>(
    key: K,
    label: string,
    options: Record<string, string>,
  ) => (
    <div className="grid gap-1.5">
      <Label>{label}</Label>
      <Select value={String(prefs[key])} onValueChange={(v) => set(key, v as MyDcaPreferences[K])}>
        <SelectTrigger>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {Object.entries(options).map(([value, text]) => (
            <SelectItem key={value} value={value}>
              {text}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
    </div>
  );

  return (
    <div className="grid gap-4 sm:grid-cols-2">
      {choice("language", "Langue des communications", { fr: "Français", en: "English" })}
      {choice("notification_frequency", "Fréquence des notifications", {
        monthly: "Mensuelle",
        quarterly: "Trimestrielle",
        none: "Aucune",
      })}
      {choice("document_delivery", "Réception des documents", {
        email: "Par email",
        portal: "Sur le portail uniquement",
      })}
      <div className="grid gap-2">
        <Label>Canaux</Label>
        <label className="flex items-center gap-2 text-sm">
          <Switch checked={prefs.channel_email} onCheckedChange={(v) => set("channel_email", v)} />
          Email
        </label>
        <label className="flex items-center gap-2 text-sm">
          <Switch checked={prefs.channel_sms} onCheckedChange={(v) => set("channel_sms", v)} />
          SMS
        </label>
      </div>
      <div className="sm:col-span-2">
        <Button size="sm" disabled={mutation.isPending} onClick={save}>
          Enregistrer
        </Button>
      </div>
    </div>
  );
}

function SupportForm() {
  const [subject, setSubject] = useState("general");
  const [message, setMessage] = useState("");
  const mutation = useSendDcaSupportRequest();
  const { toast } = useToast();
  const send = () =>
    mutation.mutate(
      { subject, message },
      {
        onSuccess: () => {
          setMessage("");
          toast({ title: "Message envoyé", description: "L'équipe vous répondra ici." });
        },
        onError: (e) =>
          toast({ title: "Refusé", description: (e as Error).message, variant: "destructive" }),
      },
    );
  return (
    <div className="grid gap-3">
      <div className="grid gap-1.5">
        <Label>Sujet</Label>
        <Select value={subject} onValueChange={setSubject}>
          <SelectTrigger>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {Object.entries(SUBJECTS).map(([value, text]) => (
              <SelectItem key={value} value={value}>
                {text}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </div>
      <div className="grid gap-1.5">
        <Label>Message</Label>
        <Textarea value={message} maxLength={5000} onChange={(e) => setMessage(e.target.value)} />
      </div>
      <div>
        <Button size="sm" disabled={mutation.isPending || !message.trim()} onClick={send}>
          <Icons.Mail className="mr-1 h-4 w-4" />
          Envoyer
        </Button>
      </div>
    </div>
  );
}

export function DcaInvestorPortal() {
  const { data, isLoading, error } = useMyDca();

  if (isLoading) return <Skeleton className="h-64 w-full" />;
  if (error) return <p className="text-destructive text-sm">{(error as Error).message}</p>;
  if (!data) return null;

  const value = data.price != null ? data.units * data.price : null;
  const payments = data.payments.slice(0, 6);
  const scenarios = data.projection?.scenarios ?? [];

  return (
    <div className="space-y-4">
      <div className="grid grid-cols-2 gap-3 lg:grid-cols-3 xl:grid-cols-6">
        <Kpi label="Total investi" value={gbp(data.invested)} />
        <Kpi label="Parts détenues" value={num(data.units, 6)} />
        <Kpi
          label="Valeur actuelle"
          value={gbp(value)}
          hint={data.period ? `Clôture ${monthLabel(data.period)}` : "Aucune clôture publiée"}
        />
        <Kpi label="Valeur de la part" value={gbp(data.price)} />
        <Kpi
          label="Part du fonds"
          value={data.fundSharePct != null ? `${num(data.fundSharePct, 2)} %` : "—"}
        />
        <Kpi
          label="Fin du lock-up"
          value={day(data.lockupEnd)}
          hint={data.conversionDate ? `Conversion le ${day(data.conversionDate)}` : undefined}
        />
      </div>

      <Section title="Mes derniers versements">
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Date de valeur</TableHead>
              <TableHead>Mois</TableHead>
              <TableHead className="text-right">Montant</TableHead>
              <TableHead className="text-right">Prix de la part</TableHead>
              <TableHead className="text-right">Parts</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {payments.length === 0 && (
              <TableRow>
                <TableCell colSpan={5} className="text-muted-foreground text-center">
                  Aucun versement enregistré
                </TableCell>
              </TableRow>
            )}
            {payments.map((p, i) => (
              <TableRow key={`${p.valueDate}-${i}`}>
                <TableCell>{day(p.valueDate)}</TableCell>
                <TableCell>{monthLabel(p.period)}</TableCell>
                <TableCell className="text-right">
                  {p.amount != null ? `${num(p.amount)} ${p.currency ?? ""}` : "—"}
                </TableCell>
                <TableCell className="text-right">{gbp(p.price)}</TableCell>
                <TableCell className="text-right">
                  {p.units != null ? num(p.units, 6) : "En attente de clôture"}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </Section>

      <Section
        title="Arrêtés de NAV et documents"
        description={
          data.certified
            ? undefined
            : "Les documents du programme ne sont téléchargeables qu'avec une certification investisseur valide. Contactez l'équipe pour la renouveler."
        }
      >
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>Mois</TableHead>
              <TableHead>Document</TableHead>
              <TableHead>Référence</TableHead>
              <TableHead />
            </TableRow>
          </TableHeader>
          <TableBody>
            {data.documents.length === 0 && (
              <TableRow>
                <TableCell colSpan={4} className="text-muted-foreground text-center">
                  Aucun document disponible
                </TableCell>
              </TableRow>
            )}
            {data.documents.map((d) => (
              <TableRow key={d.id}>
                <TableCell>{monthLabel(d.period)}</TableCell>
                <TableCell>
                  <div className="font-medium">{d.title}</div>
                  <div className="text-muted-foreground text-xs">
                    {DOCUMENT_TYPES[d.documentType] ?? d.documentType}
                  </div>
                </TableCell>
                <TableCell className="font-mono text-xs">{d.reference ?? "—"}</TableCell>
                <TableCell className="text-right">
                  {data.certified && <DocumentButton document={d} />}
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      </Section>

      <Section
        title="Projection à la conversion"
        description={
          data.projection
            ? `Valeur estimée de vos parts actuelles en ${monthLabel(data.projection.lastMonth)}, selon les scénarios du dernier prévisionnel. Les performances passées ne préjugent pas des performances futures.`
            : undefined
        }
      >
        {scenarios.length === 0 ? (
          <p className="text-muted-foreground text-sm">Aucune projection disponible.</p>
        ) : (
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>Scénario</TableHead>
                <TableHead className="text-right">Performance mensuelle</TableHead>
                <TableHead className="text-right">Prix de la part</TableHead>
                <TableHead className="text-right">Valeur estimée</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {scenarios.map((s) => (
                <TableRow key={s.name}>
                  <TableCell className="capitalize">{s.name}</TableCell>
                  <TableCell className="text-right">{num(s.monthlyReturnPct, 2)} %</TableCell>
                  <TableCell className="text-right">{gbp(s.priceEnd)}</TableCell>
                  <TableCell className="text-right font-medium">{gbp(s.value)}</TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        )}
      </Section>

      <Section
        title="Mes préférences"
        description={data.email ? `Adresse de contact : ${data.email}` : undefined}
      >
        <PreferencesForm key={JSON.stringify(data.preferences)} initial={data.preferences} />
      </Section>

      <Section title="Contacter l'équipe">
        <div className="grid gap-6 lg:grid-cols-2">
          <SupportForm />
          <div className="space-y-2">
            {data.supportRequests.length === 0 && (
              <p className="text-muted-foreground text-sm">Aucune demande envoyée.</p>
            )}
            {data.supportRequests.map((r) => (
              <div key={r.id} className="rounded-md border p-3 text-sm">
                <div className="flex items-center justify-between gap-2">
                  <span className="font-medium">{SUBJECTS[r.subject] ?? r.subject}</span>
                  <Badge variant={r.status === "open" ? "outline" : "secondary"}>
                    {REQUEST_STATUS[r.status] ?? r.status}
                  </Badge>
                </div>
                <p className="text-muted-foreground text-xs">{day(r.created_at)}</p>
                <p className="mt-1 whitespace-pre-wrap">{r.message}</p>
                {r.response && (
                  <p className="bg-muted mt-2 whitespace-pre-wrap rounded p-2">{r.response}</p>
                )}
              </div>
            ))}
          </div>
        </div>
      </Section>

      {data.faq.length > 0 && (
        <Section title="Questions fréquentes">
          <div className="space-y-2">
            {data.faq.map((q) => (
              <details key={q.id} className="rounded-md border p-3 text-sm">
                <summary className="cursor-pointer font-medium">{q.question}</summary>
                <p className="text-muted-foreground mt-2 whitespace-pre-wrap">{q.answer}</p>
              </details>
            ))}
          </div>
        </Section>
      )}
    </div>
  );
}
