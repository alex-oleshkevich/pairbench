import type { Query } from "./wire";

export function mentions(text: string): [string, Query["mention"][0]["what"]][] {
  const found = text.matchAll(/(?<![\w@])@(terminal|pr(?::(\d+))?)(?![\w/-]|[.:]\w)/g);
  const all = new Map([...found].map((m) => [m[0], m[1] === "terminal" ? ("terminal" as const) : { pull: m[2] ? Number(m[2]) : null }]));
  return [...all];
}
