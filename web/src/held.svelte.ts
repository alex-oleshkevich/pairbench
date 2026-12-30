import { SvelteMap } from "svelte/reactivity";
import { askHost } from "./api";
import { free, names, takeKeys, type Key } from "./keys";
import type { Secret } from "./wire";

/** A pasted key that waits for its message. `taken` is the secret that has its name now, `replace` that it goes when the message does. */
export interface Held extends Key { secret: Secret; saved?: boolean; taken?: Secret; replace?: boolean }

/** By session, or by the draft of a new one. Only in memory: a key must not get into the storage of the browser. */
export const held = new SvelteMap<string, Held[]>();

export const how = (key: Key, give: boolean): Secret => ({ sites: give ? [] : [key.site], header: give ? "" : key.header, give, projects: [] });

const usable = (secret: Secret, project: string) => !secret.projects.length || secret.projects.includes(project);

export const heldIn = (owner: string, text: string) => (held.get(owner) ?? []).filter((key) => names(text, key.name));

/** `there` is what the box has now. A key that is gone from it stays for an undo, unless the vault has it. */
export function swap(owner: string, text: string, there: string): string {
  const old = (held.get(owner) ?? []).filter((key) => !key.saved || names(there, key.name));
  const taken = takeKeys(text, new Map(old.map((key) => [key.name, key.value])));
  if (taken.keys.length) held.set(owner, [...old, ...taken.keys.map((key) => ({ ...key, secret: how(key, !key.site) }))]);
  return taken.text;
}

export function change(owner: string, name: string, next: Partial<Held> | null) {
  const all = held.get(owner) ?? [];
  held.set(owner, next ? all.map((key) => (key.name === name ? { ...key, ...next } : key)) : all.filter((key) => key.name !== name));
}

/** Looks whose names are taken. */
export async function look(owner: string, text: string, project: string): Promise<void> {
  const waiting = heldIn(owner, text).filter((key) => !key.saved && !key.replace);
  if (!waiting.length) return;
  const { secrets } = await askHost("vault", null);
  for (const { name, value, taken } of waiting) {
    const old = secrets[name];
    if (!old) {
      if (taken) change(owner, name, { taken: undefined });
    } else if (usable(old, project) && (await askHost("same_secret", [name, value]).catch(() => false))) {
      change(owner, name, { saved: true, taken: undefined });
    } else change(owner, name, { taken: old });
  }
}

/** Puts the keys of a message into the vault. False if a name is taken and the person has to choose. */
export async function store(owner: string, text: string, project: string): Promise<boolean> {
  const keys = heldIn(owner, text);
  if (!keys.length) return true;
  const taken = await askHost("add_secrets", keys.map(({ name, value, secret, replace }) => [name, { ...secret, value, projects: [project] }, !!replace]));
  for (const { name } of keys) {
    if (!taken.length) change(owner, name, { saved: true, replace: false, taken: undefined });
    else if (taken.includes(name)) change(owner, name, { saved: false, replace: false });
  }
  if (taken.length) await look(owner, text, project);
  return !taken.length;
}

/** Leaves only the keys that a text names. */
export const release = (owner: string, text = "") => held.set(owner, heldIn(owner, text));

export async function another(owner: string, name: string): Promise<string> {
  const { secrets } = await askHost("vault", null);
  const mine = held.get(owner) ?? [];
  const next = free(name, (n) => n in secrets || mine.some((key) => key.name === n));
  change(owner, name, { name: next, taken: undefined });
  return next;
}

/** What other projects use is changed in the settings. */
export const canReplace = (key: Held, project: string) => key.taken?.projects.length === 1 && key.taken.projects[0] === project;
