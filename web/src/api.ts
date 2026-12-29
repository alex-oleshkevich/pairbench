import { link } from "./link.svelte";
import { asksOnly } from "./rules";
import type { HostQuery, Of, ProjectAsk, Query, Row } from "./wire";
import { said, t } from "./words";

async function post<T>(path: string, body: unknown, key?: string, again = false): Promise<T> {
  let answer: Response;
  for (;;) {
    try {
      answer = await fetch(path, {
        method: "POST",
        headers: { "content-type": "application/json", ...(key && { authorization: `Bearer ${key}` }) },
        body: JSON.stringify(body),
      });
      break;
    } catch {
      if (!again) throw new Error(t("Нет связи с хостом."));
    }
    do await new Promise((done) => setTimeout(done, 1000));
    while (link.state !== "open");
  }
  if (answer.status === 403) throw new Error(t("Хост больше не пускает это устройство."));
  const result = (await answer.json()) as { Ok: T } | { Err: string };
  if ("Err" in result) throw new Error(said(result.Err));
  return result.Ok;
}

/** Questions without anything to tell are only a name, as the worker reads them. */
function named(name: string, about: unknown) {
  return about === null && name !== "rules" ? name : { [name]: about };
}

export function askHost<K extends keyof HostQuery>(name: K, about: HostQuery[K][0]): Promise<HostQuery[K][1]> {
  return post("/api/host", named(name, about), link.key, asksOnly(name, about));
}

export function askWorker<K extends keyof Query>(worker: string, name: K, about: Query[K][0]): Promise<Query[K][1]> {
  return post(`/api/worker/${encodeURIComponent(worker)}`, named(name, about), link.key, asksOnly(name, about));
}

export function askSession<K extends keyof Of>(row: Row, name: K, about: Of[K][0], dir?: string): Promise<Of[K][1]> {
  const of = { session: row.id, dir, what: named(name, about) };
  return post(`/api/worker/${encodeURIComponent(row.worker)}`, { of }, link.key, asksOnly(name, about));
}

export function askProject<T>(worker: string, project: string, what: ProjectAsk): Promise<T> {
  return askWorker(worker, "about", { project, what });
}

/** Pull requests of a project without a session. */
export function askPulls<K extends keyof Of>(worker: string, project: string, name: K, about: Of[K][0]): Promise<Of[K][1]> {
  return askWorker(worker, "pulls", { project, what: named(name, about) });
}

export async function pair(code: string, name: string) {
  const { key } = await post<{ key: string }>("/api/pair", { kind: "client", code, name });
  link.useKey(key);
}

export async function download(row: Row, path: string) {
  const ticket = await askHost("ticket", { worker: row.worker, session: row.id, path, shared: false });
  const a = document.createElement("a");
  a.href = ticket.path;
  a.download = "";
  a.click();
}
