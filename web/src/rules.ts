import type { FlowRun, Item, Row, Worker, Request } from "./wire";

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
  if (["folders", "models", "terminals", "trees", "project", "talks", "flows", "keys", "vault", "same_secret", "search", "artifacts", "changes", "commits", "files", "size", "read", "dirty", "pull", "pull_log", "pull_diff", "pull_of"].includes(name)) return true;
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

export const stopped = (tool: Extract<Item, { kind: "tool" }>) => tool.status === "stopped" || (tool.status === "failed" && /interrupted by user|\[Request interrupted|The user doesn't want to proceed with this tool use/i.test(tool.output ?? ""));

/** What the person answered when they declined a call. */
export const reply = (tool: Extract<Item, { kind: "tool" }>) => (tool.status === "declined" ? /the user (?:declined this and said|wants changes to the plan): ([\s\S]*)/i.exec(tool.output ?? "")?.[1]?.trim() || null : null);

/** The output is only what the agent's CLI says about a call that the person did not let run. */
export const refusal = (output: string) => /^(error: )?the user (declined this|wants changes to the plan|doesn't want to proceed)/i.test(output);

// Pairbench writes these in the name of the person, see turns.rs and watch.rs.
export function written(text: string): { line: string; more: boolean } | null {
  if (text.startsWith("Implement this plan:\n\n")) return { line: "Implement the plan.", more: true };
  const line = /^(Continue\.|Continue where you left off\.|Implement the plan\.|Quick review of the changes)$|^Pull request #\d+ needs work\./.exec(text)?.[0];
  return line ? { line, more: line !== text } : null;
}

export interface Finding { place: string; level: string; title: string; fix: string }

// The same rules as findings() in crates/core/src/assist.rs.
export function findings(block: string, complete: boolean): Finding[] | null {
  const lines = block.split("\n").filter((line) => line.trim());
  const list: Finding[] = [];
  for (const [n, line] of lines.entries()) {
    try {
      const { place, level, title, fix = "" } = JSON.parse(line);
      if ([place, level, title, fix].some((value) => typeof value !== "string")) throw new Error();
      list.push({ place, level, title, fix });
    } catch {
      if (complete || n + 1 < lines.length) return null;
    }
  }
  return list;
}

export function review(text: string): { before: string; list: Finding[]; after: string; complete: boolean } | null {
  const open = /^```findings[ \t]*$/m.exec(text);
  if (!open) return null;
  const rest = text.slice(open.index + open[0].length);
  const close = /^```[ \t]*$/m.exec(rest);
  const list = findings(close ? rest.slice(0, close.index) : rest, !!close) ?? (close ? null : []);
  return list && { before: text.slice(0, open.index), list, after: close ? rest.slice(close.index + close[0].length) : "", complete: !!close };
}

export const planFile = (path: string) => /(^|\/)\.claude\/plans\//.test(path);

export function flowNews(old: Worker | undefined, now: Worker): "waiting" | "failed" | null {
  if (!old) return null;
  if ((now.failed ?? 0) > (old.failed ?? 0)) return "failed";
  return (now.waiting ?? 0) > (old.waiting ?? 0) ? "waiting" : null;
}

export function newsRun(runs: FlowRun[], what: "waiting" | "failed"): FlowRun | undefined {
  const asks = (run: FlowRun) => (what === "failed" ? run.state === "failed" && !run.seen : run.state === "waiting" || run.state === "interrupted");
  const at = (run: FlowRun) => Math.max(run.since, run.done.at(-1)?.to ?? 0);
  return runs.filter(asks).sort((a, b) => at(b) - at(a))[0];
}

export function sideStart(entries: { item: Item }[], created: number): number | null {
  const at = entries.findIndex(({ item }) => (item.started ?? 0) >= created * 1000);
  if (!entries.length || at === 0) return null;
  return at < 0 ? entries.length : at;
}

export const named = (text: string, titles: ReadonlyMap<string, { title: string }>) =>
  text.replace(/@session:([\w-]+)/g, (all, id) => (titles.get(id)?.title ? `@${titles.get(id)!.title}` : all));

/** The secret that a request is about. */
export function asksSecret({ kind }: Request) {
  if (kind.kind !== "other" || (kind.subject !== "secret-new" && kind.subject !== "secret-give")) return null;
  const { name, site } = JSON.parse(kind.detail) as { name: string; site?: string };
  return { fresh: kind.subject === "secret-new", name, site: (site ?? "").trim().replace(/^https?:\/\//, "").replace(/\/.*$/, "") };
}

export function arrows(event: KeyboardEvent) {
  const tabs = [...(event.currentTarget as HTMLElement).querySelectorAll<HTMLElement>('[role="tab"]')];
  const at = tabs.indexOf(event.target as HTMLElement);
  const to = ({ ArrowLeft: at - 1, ArrowRight: at + 1, Home: 0, End: -1 } as Record<string, number>)[event.key];
  if (at < 0 || to === undefined) return;
  event.preventDefault();
  tabs.at(to % tabs.length)!.focus();
}
