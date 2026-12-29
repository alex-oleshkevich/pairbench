import type { Item } from "./wire";

/** What this did to an artifact: `put:name`, `delete:name` or nothing. */
export function handed(item: Item): string {
  if (item.kind !== "tool" || item.name !== "pairbench · artifact" || item.status !== "done" || item.parent) return "";
  const { input } = item as { input?: Record<string, unknown> };
  const about = (input?.arguments ?? input) as Record<string, unknown> | undefined;
  const text = (key: string) => String(about?.[key] ?? "").trim();
  const [action, name] = [text("action"), text("name") || text("path").replace(/\/+$/, "").split("/").pop()!];
  return name && (action === "put" || action === "delete") ? `${action}:${name}` : "";
}

/** The names of the artifacts by the entry that shows each: the last one that handed it over. */
export function cards(all: { id: string; handed: string }[]): Map<string, string> {
  const last = new Map<string, string>();
  for (const { id, handed } of all) {
    const name = handed.slice(handed.indexOf(":") + 1);
    if (handed) last.delete(name);
    if (handed.startsWith("put:")) last.set(name, id);
  }
  return new Map([...last].map(([name, id]) => [id, name]));
}
