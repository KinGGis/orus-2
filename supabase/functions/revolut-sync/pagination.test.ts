import { assertEquals, assertRejects } from "https://deno.land/std@0.168.0/testing/asserts.ts";
import {
  advanceTransactionPages, newPaginationCursor, RevolutRangeTimeout, syncTransactionPages,
} from "./pagination.ts";

Deno.test("overlaps timestamp boundaries without importing transactions twice", async () => {
  const all = [
    { id: "a", created_at: "2026-12-01T10:00:02.000Z" },
    { id: "b", created_at: "2026-12-01T10:00:01.000Z" },
    { id: "c", created_at: "2026-12-01T10:00:01.000Z" },
    { id: "d", created_at: "2026-12-01T10:00:00.000Z" },
  ];
  const saved: string[] = [];
  await syncTransactionPages(
    async (to, count) => all.filter((t) => t.created_at < to).slice(0, count),
    async (transactions) => { saved.push(...transactions.map((transaction) => transaction.id)); },
    3,
  );
  assertEquals(saved, ["a", "b", "c", "d"]);
});

Deno.test("reports an incomplete history when a full page cannot advance", async () => {
  const sameDate = Array.from({ length: 4 }, (_, i) => ({
    id: String(i),
    created_at: "2026-12-01T10:00:00.000Z",
  }));
  await assertRejects(
    () => syncTransactionPages(
      async (to, count) => sameDate.filter((t) => t.created_at < to).slice(0, count),
      async () => {},
      3,
    ),
    Error,
    "historique est incomplet",
  );
});

Deno.test("propagates a storage failure instead of reporting success", async () => {
  await assertRejects(
    () => syncTransactionPages(
      async () => [{ id: "a", created_at: "2026-12-01T10:00:00.000Z" }],
      async () => { throw new Error("storage failure"); },
    ),
    Error,
    "storage failure",
  );
});

Deno.test("splits timed-out ranges without skipping or duplicating transactions", async () => {
  const all = [
    { id: "new", created_at: "2025-01-01T00:00:00.000Z" },
    { id: "old", created_at: "2001-01-01T00:00:00.000Z" },
  ];
  const saved: string[] = [];
  let timeouts = 0;
  await syncTransactionPages(
    async (to, count, from) => {
      if (!from || Date.parse(to) - Date.parse(from) > 20 * 366 * 86400000) {
        timeouts++;
        throw new RevolutRangeTimeout("timeout");
      }
      return all.filter((t) => t.created_at >= from && t.created_at < to).slice(0, count);
    },
    async (transactions) => { saved.push(...transactions.map((t) => t.id)); },
  );
  assertEquals(timeouts > 0, true);
  assertEquals(saved.sort(), ["new", "old"]);
});

Deno.test("resumes a checkpoint without skipping boundary transactions", async () => {
  const all = [
    { id: "a", created_at: "2026-01-03T00:00:00.000Z" },
    { id: "b", created_at: "2026-01-02T00:00:00.000Z" },
    { id: "c", created_at: "2026-01-02T00:00:00.000Z" },
    { id: "d", created_at: "2026-01-01T00:00:00.000Z" },
  ];
  const received: string[] = [];
  let persisted = "";
  let steps = 0;
  const get = async (to: string, count: number) => all.filter((t) => t.created_at < to).slice(0, count);
  const consume = async (items: typeof all) => { received.push(...items.map((t) => t.id)); };
  const cursor = newPaginationCursor();
  await advanceTransactionPages(cursor, get, consume, async () => {
    persisted = JSON.stringify(cursor);
    steps++;
  }, () => steps < 1, 3);
  await advanceTransactionPages(JSON.parse(persisted), get, consume, async () => {}, () => true, 3);
  assertEquals(received, ["a", "b", "c", "d"]);
});
