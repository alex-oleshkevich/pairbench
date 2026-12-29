import type { Row } from "./wire";

/** Sessions started by one that is here stand below it. The newest of each family places it. */
export function nested(rows: Row[]): [Row, number][] {
  const here = new Map(rows.map((row) => [row.id, row]));
  const under = new Map<string, Row[]>();
  for (const row of rows) if (row.parent && here.has(row.parent)) under.set(row.parent, [...(under.get(row.parent) ?? []), row]);
  const out: [Row, number][] = [];
  const seen = new Set<string>();
  function add(row: Row, depth: number) {
    seen.add(row.id);
    out.push([row, depth]);
    for (const child of under.get(row.id) ?? []) add(child, depth + 1);
  }
  for (let row of [...rows].sort((a, b) => b.updated - a.updated)) {
    while (row.parent && here.has(row.parent)) row = here.get(row.parent)!;
    if (!seen.has(row.id)) add(row, 0);
  }
  return out;
}
