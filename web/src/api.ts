import { link } from "./link.svelte";
import type { HostQuery, Of, ProjectAsk, Query, Row } from "./wire";
import { t } from "./words";

const SAID: [RegExp, string][] = [
  [/^This code is wrong or too old\.$/, t("Код неверный или устарел. Получите новый.")],
  [/^The worker (.+) is not connected\.$/, t("Воркер {0} не на связи")],
  [/^There is no project of (.+) on this worker\. Add it first\.$/, t("На этом воркере нет проекта {0}. Сначала добавьте его.")],
];

function words(error: string): string {
  for (const [server, ours] of SAID) {
    const found = server.exec(error);
    if (found) return ours.replace("{0}", found[1] ?? "");
  }
  return error;
}

async function post<T>(path: string, body: unknown, key?: string): Promise<T> {
  let answer: Response;
  try {
    answer = await fetch(path, {
      method: "POST",
      headers: { "content-type": "application/json", ...(key && { authorization: `Bearer ${key}` }) },
      body: JSON.stringify(body),
    });
  } catch {
    throw new Error(t("Нет связи с хостом."));
  }
  if (answer.status === 403) throw new Error(t("Хост больше не пускает это устройство."));
  const said = (await answer.json()) as { Ok: T } | { Err: string };
  if ("Err" in said) throw new Error(words(said.Err));
  return said.Ok;
}

/** Questions without anything to tell are only a name, as the worker reads them. */
function named(name: string, about: unknown) {
  return about === null && name !== "rules" ? name : { [name]: about };
}

export function askHost<K extends keyof HostQuery>(name: K, about: HostQuery[K][0]): Promise<HostQuery[K][1]> {
  return post("/api/host", named(name, about), link.key);
}

export function askWorker<K extends keyof Query>(worker: string, name: K, about: Query[K][0]): Promise<Query[K][1]> {
  return post(`/api/worker/${encodeURIComponent(worker)}`, named(name, about), link.key);
}

export function askSession<K extends keyof Of>(row: Row, name: K, about: Of[K][0], dir?: string): Promise<Of[K][1]> {
  const of = { session: row.id, dir, what: named(name, about) };
  return post(`/api/worker/${encodeURIComponent(row.worker)}`, { of }, link.key);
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
