/** `{0}`, `{1}` in the English text stand for any text, which may be a text of the server too. */
export function translator(list: [string, string][]): (text: string) => string {
  const exact = new Map(list.filter(([en]) => !/\{\d\}/.test(en)));
  const patterns = list.filter(([en]) => !exact.has(en)).map(([en, ours]) => {
    const parts = en.split(/\{(\d)\}/);
    const source = parts.map((part, at) => (at % 2 ? "([\\s\\S]*?)" : part.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"))).join("");
    return { pattern: new RegExp(`^${source}$`), places: parts.filter((_, at) => at % 2), ours, lines: en.includes("\n") };
  });
  const say = (text: string): string => {
    const known = exact.get(text);
    if (known !== undefined) return known;
    const long = text.includes("\n");
    for (const { pattern, places, ours, lines } of patterns) {
      const found = !long || lines ? pattern.exec(text) : null;
      if (found) return ours.replace(/\{(\d)\}/g, (all, place) => say(found[places.indexOf(place) + 1] ?? all));
    }
    return long ? text.split("\n").map(say).join("\n") : text;
  };
  return say;
}

/** Marks that reorder or hide characters are shown as their numbers, so that a command reads as it runs. */
export const plain = (text: string) =>
  text.replace(/\r\n/g, "\n").replace(/[\u0000-\u0008\u000b-\u001f\u007f-\u009f\u00ad\u061c\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff]/g, (c) => `⟨U+${c.charCodeAt(0).toString(16).toUpperCase().padStart(4, "0")}⟩`);
