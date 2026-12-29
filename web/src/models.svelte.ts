import { SvelteMap } from "svelte/reactivity";
import { askWorker } from "./api";
import type { Head, Model } from "./wire";
import { t } from "./words";

export const EFFORTS: Record<string, string> = { minimal: t("минимум"), low: t("мало"), medium: t("средне"), high: t("много"), xhigh: t("очень много"), max: t("максимум") };

const known = new SvelteMap<string, { list?: Model[]; problem?: string }>();
const asking = new Set<string>();

export const offered = (worker: string, agent: string) => known.get(`${worker}\n${agent}`);

export function askModels(worker: string, agent: string) {
  const key = `${worker}\n${agent}`;
  if (asking.has(key)) return;
  asking.add(key);
  askWorker(worker, "models", agent)
    .then(
      (list) => known.set(key, { list }),
      (e: Error) => known.set(key, { list: known.get(key)?.list, problem: e.message }),
    )
    .finally(() => asking.delete(key));
}

/** A head has none after the worker was restarted. */
export function modelsOf(head: Head, worker: string, agent: string): Model[] {
  return head.models.length ? head.models : (offered(worker, agent)?.list ?? []);
}
