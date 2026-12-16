import { serve } from "https://deno.land/std@0.168.0/http/server.ts";
import { create } from "https://deno.land/x/djwt@v3.0.1/mod.ts";
import { createClient } from 'https://esm.sh/@supabase/supabase-js@2.57.4';

const corsHeaders = {
  'Access-Control-Allow-Origin': '*',
  'Access-Control-Allow-Headers': 'authorization, x-client-info, apikey, content-type',
};

serve(async (req) => {
  if (req.method === 'OPTIONS') {
    return new Response(null, { headers: corsHeaders });
  }

  try {
    console.log('Starting token refresh...');

    const supabaseUrl = Deno.env.get('SUPABASE_URL')!;
    const supabaseServiceKey = Deno.env.get('SUPABASE_SERVICE_ROLE_KEY')!;
    const clientId = Deno.env.get('REVOLUT_CLIENT_ID')!;
    const privateKeyPem = Deno.env.get('REVOLUT_PRIVATE_KEY')!;
    const apiUrl = Deno.env.get('REVOLUT_API_URL')!;

    // Dériver l'URL API correcte
    const deriveBases = (base: string) => {
      const b = base.replace(/\/+$/, '');
      if (b.includes('sandbox-business.revolut.com') || b.includes('sandbox-b2b.revolut.com')) {
        return 'https://sandbox-b2b.revolut.com';
      }
      if (b.includes('business.revolut.com') || b.includes('b2b.revolut.com')) {
        return 'https://b2b.revolut.com';
      }
      return b;
    };

    const apiBase = deriveBases(apiUrl);
    const supabase = createClient(supabaseUrl, supabaseServiceKey);

    // Récupérer le refresh token actuel
    const { data: tokenData, error: tokenError } = await supabase
      .from('revolut_auth_tokens')
      .select('*')
      .order('created_at', { ascending: false })
      .limit(1)
      .single();

    if (tokenError || !tokenData || !tokenData.refresh_token) {
      console.error('No valid refresh token found');
      throw new Error('No valid refresh token found. Please re-authenticate.');
    }

    console.log('Found refresh token, generating new JWT assertion...');

    // Préparer la clé privée
    const pemToBinary = (pem: string): Uint8Array => {
      const base64 = pem
        .replace(/\r/g, '')
        .replace(/-----BEGIN[^-]+-----/g, '')
        .replace(/-----END[^-]+-----/g, '')
        .replace(/\\n/g, '')
        .replace(/\s+/g, '')
        .replace(/[^A-Za-z0-9+/=]/g, '');
      const raw = atob(base64);
      const arr = new Uint8Array(raw.length);
      for (let i = 0; i < raw.length; i++) arr[i] = raw.charCodeAt(i);
      return arr;
    };

    const binaryDer = pemToBinary(privateKeyPem);
    const privateKey = await crypto.subtle.importKey(
      "pkcs8",
      binaryDer,
      { name: "RSASSA-PKCS1-v1_5", hash: "SHA-256" },
      true,
      ["sign"]
    );

    // Créer le JWT client assertion. iss = domain of the registered redirect URI (Supabase host).
    const now = Math.floor(Date.now() / 1000);
    const issuerDomain = Deno.env.get('REVOLUT_JWT_ISS') || new URL(supabaseUrl).host;

    const payload = {
      iss: issuerDomain,
      sub: clientId,
      aud: 'https://revolut.com',
      iat: now,
      exp: now + 3600,
    };

    const jwt = await create(
      { alg: "RS256", typ: "JWT" },
      payload,
      privateKey
    );

    console.log('JWT created, requesting new access token...');

    // Appeler l'API Revolut pour rafraîchir le token
    const tokenResponse = await fetch(`${apiBase}/api/1.0/auth/token`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/x-www-form-urlencoded' },
      body: new URLSearchParams({
        grant_type: 'refresh_token',
        refresh_token: tokenData.refresh_token,
        client_id: clientId,
        client_assertion_type: 'urn:ietf:params:oauth:client-assertion-type:jwt-bearer',
        client_assertion: jwt,
      }),
    });

    if (!tokenResponse.ok) {
      const errorText = await tokenResponse.text();
      console.error('Token refresh failed:', errorText);
      throw new Error(`Failed to refresh token: ${tokenResponse.status} - ${errorText}`);
    }

    const newTokenData = await tokenResponse.json();
    console.log('Successfully obtained new access token');

    // Calculer la vraie expiration (40 minutes)
    const tokenCreatedAt = new Date();
    const expiresAt = new Date(tokenCreatedAt.getTime() + 40 * 60 * 1000); // 40 minutes

    // Mettre à jour le token dans la base de données
    const { error: updateError } = await supabase
      .from('revolut_auth_tokens')
      .update({
        access_token: newTokenData.access_token,
        token_type: newTokenData.token_type || 'Bearer',
        refresh_token: newTokenData.refresh_token || tokenData.refresh_token, // Garder l'ancien si pas de nouveau
        token_created_at: tokenCreatedAt.toISOString(),
        expires_at: expiresAt.toISOString(),
        updated_at: new Date().toISOString(),
      })
      .eq('id', tokenData.id);

    if (updateError) {
      console.error('Failed to update token in database:', updateError);
      throw updateError;
    }

    console.log('Token successfully refreshed and stored');

    return new Response(
      JSON.stringify({
        success: true,
        access_token: newTokenData.access_token,
        expires_at: expiresAt.toISOString(),
        message: 'Token refreshed successfully',
      }),
      {
        headers: { ...corsHeaders, 'Content-Type': 'application/json' },
        status: 200,
      }
    );

  } catch (error) {
    console.error('Error in revolut-refresh-token:', error);
    return new Response(
      JSON.stringify({
        success: false,
        error: error.message,
      }),
      {
        headers: { ...corsHeaders, 'Content-Type': 'application/json' },
        status: 500,
      }
    );
  }
});
