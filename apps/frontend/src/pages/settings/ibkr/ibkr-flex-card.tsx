import { Badge } from "@wealthfolio/ui/components/ui/badge";
import { Button } from "@wealthfolio/ui/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@wealthfolio/ui";
import { Icons } from "@wealthfolio/ui/components/ui/icons";
import { Input } from "@wealthfolio/ui/components/ui/input";
import { Label } from "@wealthfolio/ui/components/ui/label";
import { useToast } from "@wealthfolio/ui/components/ui/use-toast";
import { useEffect, useState } from "react";
import { deleteSecret, getSecret, setSecret } from "@/adapters";

// Must match the keys the server reads in apps/server/src/api/ibkr.rs.
const FLEX_TOKEN_KEY = "ibkr_flex_token";
const FLEX_QUERY_ID_KEY = "ibkr_flex_query_id";

/**
 * Flex Web Service credentials. IBKR's MCP server only exposes trades, so
 * dividends, withholding tax, interest and fees come from a Flex query that
 * each sync downloads. The token is write-only here: it is never read back.
 */
export function IbkrFlexCard() {
  const { toast } = useToast();
  const [configured, setConfigured] = useState(false);
  const [queryId, setQueryId] = useState("");
  const [token, setToken] = useState("");
  const [isSaving, setIsSaving] = useState(false);

  useEffect(() => {
    Promise.all([getSecret(FLEX_TOKEN_KEY), getSecret(FLEX_QUERY_ID_KEY)])
      .then(([storedToken, storedQueryId]) => {
        setConfigured(Boolean(storedToken && storedQueryId));
        setQueryId(storedQueryId ?? "");
      })
      .catch((error) => console.error("Error reading IBKR Flex config:", error));
  }, []);

  const handleSave = async () => {
    setIsSaving(true);
    try {
      await setSecret(FLEX_QUERY_ID_KEY, queryId.trim());
      if (token.trim()) await setSecret(FLEX_TOKEN_KEY, token.trim());
      setToken("");
      setConfigured(true);
      toast({
        title: "Flex Web Service enregistré",
        description:
          "Les dividendes, retenues, intérêts et frais seront importés à la prochaine synchronisation.",
      });
    } catch (error) {
      toast({
        title: "Enregistrement impossible",
        description: error instanceof Error ? error.message : String(error),
        variant: "destructive",
      });
    } finally {
      setIsSaving(false);
    }
  };

  const handleRemove = async () => {
    setIsSaving(true);
    try {
      await Promise.all([deleteSecret(FLEX_TOKEN_KEY), deleteSecret(FLEX_QUERY_ID_KEY)]);
      setConfigured(false);
      setQueryId("");
      setToken("");
    } catch (error) {
      toast({
        title: "Suppression impossible",
        description: error instanceof Error ? error.message : String(error),
        variant: "destructive",
      });
    } finally {
      setIsSaving(false);
    }
  };

  const canSave = queryId.trim().length > 0 && (configured || token.trim().length > 0);

  return (
    <Card>
      <CardHeader>
        <div className="flex items-center justify-between">
          <div>
            <CardTitle className="text-base">Flex Web Service</CardTitle>
            <CardDescription>Dividendes, retenues à la source, intérêts et frais</CardDescription>
          </div>
          <Badge variant={configured ? "default" : "secondary"}>
            {configured ? "Configuré" : "Non configuré"}
          </Badge>
        </div>
      </CardHeader>
      <CardContent className="space-y-4">
        <p className="text-muted-foreground text-sm">
          Dans le Client Portal IBKR, créez une Activity Flex Query avec la section « Cash
          Transactions » au format XML, puis générez un jeton Flex Web Service. Les dépôts et
          retraits ne sont pas importés : ils sont déjà déduits de l'historique de NAV.
        </p>
        <div className="grid gap-4 sm:grid-cols-2">
          <div className="space-y-2">
            <Label htmlFor="ibkr-flex-query-id">Query ID</Label>
            <Input
              id="ibkr-flex-query-id"
              value={queryId}
              onChange={(e) => setQueryId(e.target.value)}
              placeholder="123456"
            />
          </div>
          <div className="space-y-2">
            <Label htmlFor="ibkr-flex-token">Jeton</Label>
            <Input
              id="ibkr-flex-token"
              type="password"
              autoComplete="off"
              value={token}
              onChange={(e) => setToken(e.target.value)}
              placeholder={configured ? "Inchangé" : "Jeton Flex"}
            />
          </div>
        </div>
        <div className="flex flex-wrap gap-2">
          <Button onClick={handleSave} disabled={!canSave || isSaving}>
            {isSaving && <Icons.Spinner className="mr-2 h-4 w-4 animate-spin" />}
            Enregistrer
          </Button>
          {configured && (
            <Button variant="outline" onClick={handleRemove} disabled={isSaving}>
              <Icons.Trash className="mr-2 h-4 w-4" />
              Supprimer
            </Button>
          )}
        </div>
      </CardContent>
    </Card>
  );
}
