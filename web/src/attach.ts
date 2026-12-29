export interface Attached { name: string; path: string; image: boolean; done: number; size: number; error?: string }

const held = new Map<string, Attached[]>();
const key = (session: string) => `pairbench.files.${session}`;

export const attachedTo = (session: string): Attached[] => held.get(session) ?? JSON.parse(localStorage.getItem(key(session)) ?? "[]");

export function keepAttached(session: string, files: Attached[]) {
  held.set(session, files);
  // Only what is on the worker already outlives the page.
  const there = files.filter((f) => f.path);
  if (there.length) localStorage.setItem(key(session), JSON.stringify(there));
  else localStorage.removeItem(key(session));
}

const file = (path: string, image: boolean): Attached => ({ name: path.split("/").pop()!.replace(/^[0-9a-z]{8}-/, ""), path, image, done: 0, size: 0 });

export const names = (images: string[] = [], context = "") => [
  ...images.map((path) => file(path, true).name),
  ...[...context.matchAll(/\/files\/[0-9a-z]{8}-([^/\n]+)$/gm)].map((m) => m[1]!),
];

export function carried(images: string[] = [], context = ""): Attached[] {
  const others: Attached[] = [];
  // The files come first in the context, one paragraph each; what follows is read anew from the text.
  for (const part of context.split("\n\n")) {
    const path = /^[^\n]*?: (\/[^\n]*\/files\/[0-9a-z]{8}-[^/\n]+)$/.exec(part)?.[1];
    if (!path) break;
    others.push(file(path, false));
  }
  return [...images.map((path) => file(path, true)), ...others];
}
