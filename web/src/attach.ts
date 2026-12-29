export interface Attached { name: string; path: string; image: boolean; done: number; size: number; error?: string }

/** What is written but not sent stays when another session is looked at. */
export const attached = new Map<string, Attached[]>();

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
