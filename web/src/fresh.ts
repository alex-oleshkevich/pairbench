import type { Item } from "./wire";

export function freshIn(item: Item): "files" | "browser" | null {
  if (item.kind !== "tool" || item.status !== "done") return null;
  if (item.tool === "edit" || item.diff) return "files";
  if (/browser/i.test(item.name) && /^open\b/i.test(item.title)) return "browser";
  return null;
}
