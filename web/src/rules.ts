import type { Item, Row, Worker } from "./wire";

export function folderName(path: string): string {
  return path.replace(/(?!^)\/+$/, "").split("/").pop() || path;
}

export function shelf(row: Row, now: number): "pinned" | "later" | "done" | null {
  const waits = row.state === "waiting";
  if (row.archived && !waits) return "done";
  if (row.folder === "pinned") return "pinned";
  return !waits && row.folder?.startsWith("later:") && Number(row.folder.slice(6)) > now / 1000 ? "later" : null;
}

export const ready = (row: Row) => row.state === "ready" && !row.commands;

export function localOnly(url: string): { port: string } | null {
  const at = URL.parse(url);
  if (!at || !["127.0.0.1", "localhost", "[::1]"].includes(at.hostname)) return null;
  return { port: at.port || (at.protocol === "https:" ? "443" : "80") };
}

export const answered = (field: string, sent: string, found: string) => (field === sent ? found : field);

export function asksOnly(name: string, about: unknown): boolean {
  if (["folders", "models", "terminals", "trees", "project", "talks", "flows", "keys", "vault", "search", "artifacts", "changes", "commits", "files", "size", "read", "pull", "pull_log", "pull_diff", "pull_of"].includes(name)) return true;
  if (name === "rules") return about === null;
  if (name === "later") return (about as { what: unknown }).what === null;
  if (name === "watch") return (about as { on: unknown }).on === null;
  if (name === "about") {
    const { what } = about as { what: unknown };
    return what === "issues" || what === "docs" || (typeof what === "object" && !!what && ("issue" in what || "doc" in what));
  }
  return false;
}

export function projectName(dir: string, worker: string, workers: Iterable<Worker>): string {
  const name = folderName(dir);
  const twin = [...workers].some((w) => w.name !== worker && w.projects.some((p) => folderName(p) === name));
  return twin ? `${name} · ${worker}` : name;
}

export const stopped = (tool: Extract<Item, { kind: "tool" }>) => tool.status === "stopped" || (tool.status === "failed" && /interrupted by user|\[Request interrupted/i.test(tool.output ?? ""));

export const planFile = (path: string) => /(^|\/)\.claude\/plans\//.test(path);

export function flowNews(old: Worker | undefined, now: Worker): "waiting" | "failed" | null {
  if (!old) return null;
  if ((now.failed ?? 0) > (old.failed ?? 0)) return "failed";
  return (now.waiting ?? 0) > (old.waiting ?? 0) ? "waiting" : null;
}

export function sideStart(entries: { item: Item }[], created: number): number | null {
  const at = entries.findIndex(({ item }) => (item.started ?? 0) >= created * 1000);
  if (!entries.length || at === 0) return null;
  return at < 0 ? entries.length : at;
}

export const named = (text: string, titles: ReadonlyMap<string, { title: string }>) =>
  text.replace(/@session:([\w-]+)/g, (all, id) => (titles.get(id)?.title ? `@${titles.get(id)!.title}` : all));

export function arrows(event: KeyboardEvent) {
  const tabs = [...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>('[role="tab"]')];
  const at = tabs.indexOf(event.target as HTMLElement);
  const to = ({ ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: -1 } as Record<string, number>)[event.key];
  if (at < 0 || to === undefined) return;
  event.preventDefault();
  tabs.at(to % tabs.length)!.focus();
}
