import { renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const state = vi.hoisted(() => ({
  role: "viewer",
  permissions: [] as { resource: string; action: string; allowed: boolean }[],
}));

vi.mock("./supabase-client", () => ({
  orusSupabase: {
    auth: { getUser: async () => ({ data: { user: { id: "user-1" } } }) },
    from: (table: string) => ({
      select: () => ({
        eq: () =>
          table === "user_roles"
            ? { maybeSingle: async () => ({ data: { role: state.role } }) }
            : Promise.resolve({ data: state.permissions }),
      }),
    }),
  },
}));

import { usePermissions } from "./admin-hooks";

describe("usePermissions fund writes", () => {
  beforeEach(() => {
    state.role = "viewer";
    state.permissions = [
      { resource: "stocks", action: "view", allowed: true },
      { resource: "stocks", action: "edit", allowed: true },
      { resource: "stocks", action: "delete", allowed: false },
    ];
  });

  it.each(["viewer", "analyst"])("denies writes to %s even with a grant", async (role) => {
    state.role = role;
    const { result } = renderHook(() => usePermissions());
    await waitFor(() => expect(result.current.loading).toBe(false));

    expect(result.current.canView("stocks")).toBe(true);
    expect(result.current.canEdit("stocks")).toBe(false);
  });

  it.each(["admin", "portfolio_manager", "trader"])(
    "requires the specific permission for %s",
    async (role) => {
      state.role = role;
      const { result } = renderHook(() => usePermissions());
      await waitFor(() => expect(result.current.loading).toBe(false));

      expect(result.current.canEdit("stocks")).toBe(true);
      expect(result.current.canDelete("stocks")).toBe(false);
      expect(result.current.canCreate("stocks")).toBe(false);
    }
  );

  it("allows superadmin writes without a permission entry", async () => {
    state.role = "superadmin";
    state.permissions = [];
    const { result } = renderHook(() => usePermissions());
    await waitFor(() => expect(result.current.loading).toBe(false));

    expect(result.current.canCreate("stocks")).toBe(true);
    expect(result.current.canEdit("stocks")).toBe(true);
  });
});
