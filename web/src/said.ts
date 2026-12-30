/** `{0}` in a text stands for any words, and `{0!}` in the translation for one more text of the server. */
export function translator(list: [string, string][]): (text: string) => string {
  const exact = new Map(list.filter(([en]) => !/\{\d\}/.test(en)));
  const patterns = list.filter(([en]) => !exact.has(en)).map(([en, ours]) => {
    const parts = en.split(/\{(\d)\}/);
    const source = parts.map((part, at) => (at % 2 ? "([\\s\\S]*?)" : part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))).join("");
    const own = parts.filter((_, at) => at % 2 === 0).join("").length;
    return { pattern: new RegExp(`^${source}$`), places: parts.filter((_, at) => at % 2), ours, own, lines: en.includes("\n") };
  });
  // The one that says the most itself is tried first.
  patterns.sort((a, b) => b.own - a.own);
  const say = (text: string, deeper: number): string => {
    const known = exact.get(text);
    if (known !== undefined) return known;
    const long = text.includes("\n");
    for (const { pattern, places, ours, lines } of patterns) {
      const found = !long || lines ? pattern.exec(text) : null;
      if (!found) continue;
      return ours.replace(/\{(\d)(!?)\}/g, (all, place, server) => {
        const own = found[places.indexOf(place) + 1] ?? all;
        return server && deeper ? say(own, deeper - 1) : own;
      });
    }
    return long ? text.split("\n").map((line) => say(line, deeper)).join("\n") : text;
  };
  return (text) => say(text, 3);
}

/** Marks that reorder or hide characters are shown as their numbers, so that a command reads as it runs. */
export const plain = (text: string) =>
  text.replace(/\r\n/g, "\n").replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u00ad\u061c\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff]/g, (c) => `⟨U+${c.charCodeAt(0).toString(16).toUpperCase().padStart(4, "0")}⟩`);
