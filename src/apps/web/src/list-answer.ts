type Answer = Readonly<Record<string, unknown>>;

/** The cursor, search input and faults belong to the list, even when the
 * table reads /list/rows because other components use its answer too. */
export function listKey(path: string): string {
  return path.replace(/^\//, "").replace(/\/rows$/, "");
}

/** The first drawing says which fields the screen reads. A search replaces
 * them all, including clearing an absent value. Paging only extends rows. */
export function listAnswer(before: unknown, answer: Answer, append = false): unknown {
  const rows = Array.isArray(answer.rows) ? answer.rows : [];
  if (before && typeof before === "object" && "rows" in before && Array.isArray(before.rows)) {
    if (append) return { ...before, rows: [...before.rows, ...rows] };
    return Object.fromEntries(Object.keys(before).map((key) => [key, key === "rows" ? rows : answer[key] ?? null]));
  }
  return append && Array.isArray(before) ? [...before, ...rows] : rows;
}
