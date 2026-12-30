import a from "./en/a.json";
import b from "./en/b.json";
import c from "./en/c.json";
import server from "../../words/said.ru.json";
import { translator } from "./said";

export { plain } from "./said";

const EN: Record<string, string> = { ...a, ...b, ...c };
const KEY = "pairbench.language";

export type Language = "ru" | "en";

export const language: Language = (() => {
  const kept = globalThis.localStorage?.getItem(KEY);
  if (kept === "ru" || kept === "en") return kept;
  return globalThis.navigator?.language.startsWith("ru") ? "ru" : "en";
})();

/** A text of the server, which is English. */
export const said = language === "ru" ? translator(server as [string, string][]) : (text: string) => text;

/** Only what the server added is translated: the rest are the words of a person. */
export const titled = (title: string): string => {
  const copy = title.endsWith(" (copy)");
  const name = copy ? title.slice(0, -7) : title;
  const own = name.startsWith("Side chat: ") ? said("Side chat: ") + name.slice(11) : name;
  return copy ? (language === "ru" ? said(" (copy)") : "Copy: ") + own : own;
};

export function speak(next: Language) {
  localStorage.setItem(KEY, next);
  location.reload();
}

/** The Russian text is the key. `{0}`, `{1}` stand for the values. */
export function t(text: string, ...values: (string | number)[]): string {
  const said = language === "en" ? (EN[text] ?? text) : text;
  return values.length ? said.replace(/\{(\d)\}/g, (_, at) => String(values[Number(at)])) : said;
}

/** 1 файл, 2 файла, 5 файлов. In English the key is `файл|файла|файлов` and the value `file|files`. */
export function many(count: number, one: string, few: string, more: string): string {
  if (language === "en") {
    const [single, plural] = (EN[`${one}|${few}|${more}`] ?? `${one}|${more}`).split("|");
    return `${count} ${count === 1 ? single : plural}`;
  }
  const [ten, hundred] = [count % 10, count % 100];
  const word = ten === 1 && hundred !== 11 ? one : ten >= 2 && ten <= 4 && (hundred < 12 || hundred > 14) ? few : more;
  return `${count} ${word}`;
}
