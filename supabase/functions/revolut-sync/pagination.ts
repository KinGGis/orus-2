export interface DatedTransaction {
  id: string;
  created_at: string;
}

export class RevolutRangeTimeout extends Error {}

interface Range {
  from?: number;
  to: number;
  previousOldest?: number;
  boundaryIds?: string[];
}

export interface PaginationCursor {
  ranges: Range[];
}

export function newPaginationCursor(): PaginationCursor {
  return { ranges: [{ to: Date.now() }] };
}

export async function advanceTransactionPages<T extends DatedTransaction>(
  cursor: PaginationCursor,
  getPage: (to: string, count: number, from?: string) => Promise<T[]>,
  consume: (transactions: T[]) => Promise<void>,
  checkpoint: () => Promise<void>,
  shouldContinue: () => boolean,
  count = 1000,
): Promise<void> {
  while (cursor.ranges.length > 0 && shouldContinue()) {
    const range = cursor.ranges[cursor.ranges.length - 1];
    let page: T[];
    try {
      page = await getPage(
        new Date(range.to).toISOString(),
        count,
        range.from === undefined ? undefined : new Date(range.from).toISOString(),
      );
    } catch (error) {
      if (!(error instanceof RevolutRangeTimeout)) throw error;
      const start = range.from ?? 0;
      const middle = Math.floor((start + range.to) / 2);
      if (middle <= start || middle >= range.to) throw error;
      cursor.ranges.pop();
      cursor.ranges.push({ from: start, to: middle });
      cursor.ranges.push({ ...range, from: middle });
      await checkpoint();
      continue;
    }
    if (page.length > count) throw new Error("Revolut a renvoyé une page trop grande");

    let oldest = Number.POSITIVE_INFINITY;
    let previous = Number.POSITIVE_INFINITY;
    const fresh: T[] = [];
    for (const transaction of page) {
      const timestamp = Date.parse(transaction.created_at);
      if (!transaction.id || !Number.isFinite(timestamp)) {
        throw new Error("Transaction Revolut sans identifiant ou date valide");
      }
      if (timestamp > previous || timestamp >= range.to || (range.from !== undefined && timestamp < range.from)) {
        throw new Error("Page Revolut hors ordre ou hors période");
      }
      previous = timestamp;
      oldest = Math.min(oldest, timestamp);
      if (!range.boundaryIds?.includes(transaction.id)) fresh.push(transaction);
    }
    if (fresh.length > 0) await consume(fresh);
    if (page.length < count) {
      cursor.ranges.pop();
    } else {
      if (range.previousOldest !== undefined && oldest >= range.previousOldest) {
        throw new Error("Pagination Revolut bloquée sur des transactions de même date ; l'historique est incomplet");
      }
      range.previousOldest = oldest;
      range.boundaryIds = page.filter((t) => Date.parse(t.created_at) === oldest).map((t) => t.id);
      range.to = oldest + 1;
    }
    await checkpoint();
  }
}

export async function syncTransactionPages<T extends DatedTransaction>(
  getPage: (to: string, count: number, from?: string) => Promise<T[]>,
  consume: (transactions: T[]) => Promise<void>,
  count = 1000,
): Promise<void> {
  await advanceTransactionPages(newPaginationCursor(), getPage, consume, async () => {}, () => true, count);
}
