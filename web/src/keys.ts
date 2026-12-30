import table from "../../words/keys.json" with { type: "json" };

export interface Key { name: string; value: string; site: string; header: string }

interface Shape { name: string; pattern: string; site?: string; header?: string; page?: string }

const shapes: (Shape & { all: RegExp })[] = table.shapes.map((shape) => ({ ...shape, all: new RegExp(shape.pattern, "g") }));
const line = new RegExp(table.line, "gm");
const [secret, address, common] = [table.secret, table.address, table.public].map((source) => new RegExp(source)) as [RegExp, RegExp, RegExp];
const sample = new RegExp(table.sample, "i");
const BEFORE = /(?:^|[^A-Za-z0-9_])([A-Z][A-Z0-9_]{1,63})["']?[ \t]*[:=][ \t]*["']?$/;
const SHORTEST = 16;

const random = (body: string) => /[a-z]/.test(body) && /[A-Z]{2}/.test(body);

export const shapeOf = (site: string) => shapes.find((shape) => shape.site === site && shape.page) ?? shapes.find((shape) => shape.site === site);

export const mentioned = (name: string) => `@secret:${name}`;

/** Whether the text names this secret and not one whose name goes on. */
export const names = (text: string, name: string) => renamed(text, name, "") !== text;

export const renamed = (text: string, name: string, by: string) => text.replace(new RegExp(`@secret:${name}(?![A-Za-z0-9_])`, "g"), () => by);

export const free = (name: string, taken: (name: string) => boolean) => {
  let next = name;
  for (let n = 2; taken(next); n += 1) next = `${name}_${n}`;
  return next;
};

/** Takes the keys out of a text and leaves their names there. `known` has the values by the names in use. */
export function takeKeys(text: string, known: ReadonlyMap<string, string> = new Map()): { text: string; keys: Key[] } {
  const found: (Key & { at: number })[] = [];
  const add = (key: Key & { at: number }) => {
    if (!found.some((old) => key.at < old.at + old.value.length && old.at < key.at + key.value.length)) found.push(key);
  };
  if (text.length < SHORTEST) return { text, keys: [] };
  for (const { all, name, site = "", header = "" } of shapes) {
    for (const match of text.matchAll(all)) {
      const [value, body] = match;
      if (/[\w-]/.test(text[match.index - 1] ?? "") || /[\w-]/.test(text[match.index + value.length] ?? "")) continue;
      if (body && !(random(body) && (name === "HF_TOKEN" || /\d/.test(body)))) continue;
      const own = BEFORE.exec(text.slice(Math.max(0, match.index - 100), match.index).split("\n").pop()!)?.[1];
      if (own && common.test(own)) continue;
      add({ at: match.index, name: own ?? name, value, site, header });
    }
  }
  for (const match of text.matchAll(line)) {
    const [whole, name, ...quoted] = match as unknown as [string, string, ...(string | undefined)[]];
    const value = quoted.find((own) => own !== undefined)!;
    const says = secret.test(name) && /[A-Za-z]/.test(value) && /\d/.test(value) && !sample.test(value);
    if (common.test(name) || !(says || address.test(value))) continue;
    add({ at: match.index + whole.indexOf(value, whole.indexOf("=")), name, value, site: "", header: "" });
  }
  found.sort((a, b) => a.at - b.at);
  const all = new Map(known);
  const keys: Key[] = [];
  let [done, from] = ["", 0];
  for (const { at, ...key } of found) {
    const same = [...all].find(([, value]) => value === key.value)?.[0];
    const name = same ?? free(key.name, (n) => all.has(n));
    if (!same) {
      all.set(name, key.value);
      keys.push({ ...key, name });
    }
    done += text.slice(from, at) + mentioned(name);
    from = at + key.value.length;
  }
  return { text: done + text.slice(from), keys };
}
