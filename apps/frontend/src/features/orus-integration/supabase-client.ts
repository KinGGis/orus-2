/**
 * Supabase client for accessing Orus data
 * This provides direct access to existing Orus tables in Supabase
 */
import { createClient } from "@supabase/supabase-js";
import type { OrusDatabase } from "./types";

// Orus Supabase configuration
const SUPABASE_URL = "https://bujfwfqmfsgaibnmuvml.supabase.co";
const SUPABASE_ANON_KEY =
  "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJzdXBhYmFzZSIsInJlZiI6ImJ1amZ3ZnFtZnNnYWlibm11dm1sIiwicm9sZSI6ImFub24iLCJpYXQiOjE3NDUyNzUyMzYsImV4cCI6MjA2MDg1MTIzNn0.5dzs-01w-2tm21tfDmJIHzHFAnjBEKCapZfLSBLUiUo";

export const orusSupabase = createClient<OrusDatabase>(SUPABASE_URL, SUPABASE_ANON_KEY, {
  auth: {
    storage: typeof window !== "undefined" ? localStorage : undefined,
    persistSession: true,
    autoRefreshToken: true,
    storageKey: "orus-auth-token",
  },
});

interface ReferenceRateDatabase {
  public: {
    Tables: Record<string, never>;
    Views: Record<string, never>;
    Functions: {
      orus_reference_rate: {
        Args: { p_from: string; p_to: string; p_date: string };
        Returns: { rate: number; rate_date: string; source: string }[];
      };
    };
  };
}

export const orusReferenceRates = createClient<ReferenceRateDatabase>(SUPABASE_URL, SUPABASE_ANON_KEY, {
  accessToken: async () => {
    const { data, error } = await orusSupabase.auth.getSession();
    if (error) throw error;
    return data.session?.access_token ?? null;
  },
});

// Re-export for convenience
export { SUPABASE_URL };
