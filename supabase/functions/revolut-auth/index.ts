import { serve } from "https://deno.land/std@0.168.0/http/server.ts";
import { create } from "https://deno.land/x/djwt@v3.0.1/mod.ts";

const corsHeaders = {
  'Access-Control-Allow-Origin': '*',
  'Access-Control-Allow-Headers': 'authorization, x-client-info, apikey, content-type',
};

// Orus web app origins allowed as post-consent redirect targets (prod, staging, Vercel previews).
// Extra origins can be added with APP_ALLOWED_ORIGINS (comma-separated).
const DEFAULT_APP_URL = 'https://orus-2.vercel.app';
const DEFAULT_ALLOWED_ORIGINS = [
  'https://orus-2.vercel.app',
  'https://orus-2-git-staging-web-test-rgisweb3-gmailcoms-projects.vercel.app',
];
const VERCEL_PREVIEW_ORIGIN = /^https:\/\/orus-2-[a-z0-9-]+-rgisweb3-gmailcoms-projects\.vercel\.app$/;

function safeOrigin(value: string): string | null {
  try {
    return new URL(value).origin;
  } catch {
    return null;
  }
}

function allowedOrigins(): string[] {
  const extra = (Deno.env.get('APP_ALLOWED_ORIGINS') || '')
    .split(',')
    .map((o) => safeOrigin(o.trim()))
    .filter((o): o is string => !!o);
  const appOrigin = safeOrigin(Deno.env.get('APP_URL') || '');
  return [...DEFAULT_ALLOWED_ORIGINS, ...extra, ...(appOrigin ? [appOrigin] : [])];
}

function defaultAppRedirect(): string {
  const base = safeOrigin(Deno.env.get('APP_URL') || '') || DEFAULT_APP_URL;
  return `${base}/accounting`;
}

// Only redirect to known Orus origins; anything else falls back to the default app URL.
function resolveAppRedirect(candidate: string | null | undefined): string {
  if (!candidate) return defaultAppRedirect();
  try {
    const target = new URL(candidate);
    if (allowedOrigins().includes(target.origin) || VERCEL_PREVIEW_ORIGIN.test(target.origin)) {
      return target.toString();
    }
  } catch { /* invalid URL */ }
  console.warn('Rejected app redirect:', candidate);
  return defaultAppRedirect();
}

function redirectToApp(appRedirect: string, params: Record<string, string>): Response {
  const target = new URL(appRedirect);
  for (const [k, v] of Object.entries(params)) target.searchParams.set(k, v);
  return new Response(null, { status: 302, headers: { ...corsHeaders, 'Location': target.toString() } });
}

serve(async (req) => {
  if (req.method === 'OPTIONS') {
    return new Response(null, { headers: corsHeaders });
  }

  try {
    const url = new URL(req.url);
    const clientId = Deno.env.get('REVOLUT_CLIENT_ID');
    const privateKeyPem = Deno.env.get('REVOLUT_PRIVATE_KEY');
    const apiUrl = Deno.env.get('REVOLUT_API_URL');
    const baseApi = apiUrl ? apiUrl.replace(/\/+$/, '') : null;
    // Map to proper UI and API hosts per Revolut docs
    const deriveBases = (base: string) => {
      const b = base.replace(/\/+$/, '');
      if (b.includes('sandbox-business.revolut.com')) {
        return { uiBase: 'https://sandbox-business.revolut.com', apiBase: 'https://sandbox-b2b.revolut.com' };
      }
      if (b.includes('business.revolut.com')) {
        return { uiBase: 'https://business.revolut.com', apiBase: 'https://b2b.revolut.com' };
      }
      if (b.includes('sandbox-b2b.revolut.com')) {
        return { uiBase: 'https://sandbox-business.revolut.com', apiBase: 'https://sandbox-b2b.revolut.com' };
      }
      if (b.includes('b2b.revolut.com')) {
        return { uiBase: 'https://business.revolut.com', apiBase: 'https://b2b.revolut.com' };
      }
      return { uiBase: b, apiBase: b };
    };
    const { uiBase, apiBase: apiBaseResolved } = baseApi ? deriveBases(baseApi) : { uiBase: null, apiBase: null } as any;

    if (!clientId || !privateKeyPem || !apiBaseResolved || !uiBase) {
      throw new Error('Missing Revolut configuration');
    }

    const functionsBase = (Deno.env.get('SUPABASE_URL') || url.origin).replace(/\/+$/, '');
    // Must match the OAuth redirect URI registered with the Revolut API certificate.
    const redirectUri = `${functionsBase}/functions/v1/revolut-auth/callback`;

    // Si c'est un callback avec un code d'autorisation
    if (url.pathname.includes('/callback')) {
      let code = url.searchParams.get('code');
      let error = url.searchParams.get('error');
      let state = url.searchParams.get('state');

      // Support both GET (query) and POST (form_post) callback modes
      const method = req.method || 'GET';
      const contentType = req.headers.get('content-type') || '';
      console.log('Callback reached. Method:', method, 'Content-Type:', contentType);

      if (!code && method === 'POST') {
        try {
          if (contentType.includes('application/x-www-form-urlencoded')) {
            const form = new URLSearchParams(await req.text());
            code = form.get('code') ?? code;
            error = form.get('error') ?? error;
            state = form.get('state') ?? state;
          } else if (contentType.includes('application/json')) {
            const body = await req.json().catch(() => null);
            if (body) {
              code = body.code ?? code;
              error = body.error ?? error;
              state = body.state ?? state;
            }
          } else {
            try {
              const formData = await req.formData();
              for (const [k, v] of formData.entries()) {
                if (k === 'code' && typeof v === 'string') code = v;
                if (k === 'error' && typeof v === 'string') error = v;
                if (k === 'state' && typeof v === 'string') state = v;
              }
            } catch (_) { /* ignore */ }
          }
        } catch (parseErr) {
          console.error('Error parsing POST callback body:', parseErr);
        }
      }

      const appRedirect = resolveAppRedirect(state);

      if (error) {
        console.error('Revolut authorization error:', error);
        return redirectToApp(appRedirect, { revolut_error: `Autorisation refusée : ${error}` });
      }

      if (!code) {
        console.error('No authorization code in callback. method=', method, 'contentType=', contentType);
        return redirectToApp(appRedirect, { revolut_error: "Aucun code d'autorisation reçu de Revolut" });
      }

      console.log('Received authorization code, exchanging for tokens...');

      // Préparer la clé privée (robuste à tous les formats PEM)
      const pemToBinary = (pem: string): Uint8Array => {
        const base64 = pem
          .replace(/\r/g, '')
          .replace(/-----BEGIN[^-]+-----/g, '')
          .replace(/-----END[^-]+-----/g, '')
          .replace(/\\n/g, '') // supprime les \n littéraux
          .replace(/\s+/g, '')  // supprime tous les espaces/blancs
          .replace(/[^A-Za-z0-9+/=]/g, ''); // garde uniquement les caractères base64
        const raw = atob(base64);
        const arr = new Uint8Array(raw.length);
        for (let i = 0; i < raw.length; i++) arr[i] = raw.charCodeAt(i);
        return arr;
      };

      const privateKey = await crypto.subtle.importKey(
        "pkcs8",
        pemToBinary(privateKeyPem),
        { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
        true,
        ["sign"]
      );

      // Créer le JWT client assertion. Per Revolut docs, iss is the redirect URI domain (no scheme).
      const now = Math.floor(Date.now() / 1000);
      const issuerDomain = Deno.env.get('REVOLUT_JWT_ISS') || new URL(redirectUri).host;
      const jwt = await create(
        { alg: "RS256", typ: "JWT" },
        { iss: issuerDomain, sub: clientId, aud: 'https://revolut.com', iat: now, exp: now + 3600 },
        privateKey
      );

      const tokenResponse = await fetch(`${apiBaseResolved}/api/1.0/auth/token`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
        body: new URLSearchParams({
          grant_type: 'authorization_code',
          code: code,
          redirect_uri: redirectUri,
          client_id: clientId,
          client_assertion_type: 'urn:ietf:params:oauth:client-assertion-type:jwt-bearer',
          client_assertion: jwt,
        }),
      });

      if (!tokenResponse.ok) {
        const errorText = await tokenResponse.text();
        console.error('Token exchange failed:', tokenResponse.status, errorText);
        return redirectToApp(appRedirect, {
          revolut_error: `Échange du code refusé par Revolut (${tokenResponse.status}). Vérifiez le certificat et le client ID.`,
        });
      }

      const tokenData = await tokenResponse.json();
      console.log('Successfully obtained access token');

      const { createClient } = await import('https://esm.sh/@supabase/supabase-js@2.57.4');
      const supabase = createClient(Deno.env.get('SUPABASE_URL')!, Deno.env.get('SUPABASE_SERVICE_ROLE_KEY')!);

      // L'access_token Revolut expire après 40 minutes ; le refresh_token après 90 jours
      const tokenCreatedAt = new Date();
      const accessTokenExpiresAt = new Date(tokenCreatedAt.getTime() + 40 * 60 * 1000);

      const { error: dbError } = await supabase
        .from('revolut_auth_tokens')
        .upsert({
          access_token: tokenData.access_token,
          token_type: tokenData.token_type || 'Bearer',
          refresh_token: tokenData.refresh_token || null,
          token_created_at: tokenCreatedAt.toISOString(),
          expires_at: accessTokenExpiresAt.toISOString(),
        });

      if (dbError) {
        console.error('Failed to store token:', dbError);
        return redirectToApp(appRedirect, { revolut_error: 'Token Revolut obtenu mais non enregistré en base' });
      }

      return redirectToApp(appRedirect, {
        revolut_connected: 'true',
        expires_at: accessTokenExpiresAt.toISOString(),
      });
    }

    // Sinon, générer l'URL d'autorisation
    const appRedirect = resolveAppRedirect(url.searchParams.get('app_redirect_uri') || req.headers.get('origin'));
    console.log('Generating Revolut authorization URL. Redirect URI:', redirectUri, 'App redirect:', appRedirect);

    // Le paramètre state transmet l'URL de retour finale (revalidée au callback)
    const authUrl = `${uiBase}/app-confirm?client_id=${clientId}&redirect_uri=${encodeURIComponent(redirectUri)}&response_type=code&response_mode=form_post&scope=READ&state=${encodeURIComponent(appRedirect)}`;

    return new Response(
      JSON.stringify({
        success: true,
        authorization_url: authUrl,
        message: 'Redirect user to this URL to authorize',
      }),
      { headers: { ...corsHeaders, 'Content-Type': 'application/json' }, status: 200 }
    );

  } catch (error) {
    console.error('Error in revolut-auth:', error);
    return new Response(
      JSON.stringify({ success: false, error: error.message }),
      { headers: { ...corsHeaders, 'Content-Type': 'application/json' }, status: 500 }
    );
  }
});
