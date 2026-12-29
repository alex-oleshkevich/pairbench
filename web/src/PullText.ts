import type { Pull } from "./wire";
import { t } from "./words";

const LATIN = "a b v g d e zh z i y k l m n o p r s t u f h ts ch sh sch . y . e yu ya".split(" ");

export function slug(title: string): string {
  const latin = title.toLowerCase().replaceAll("\u0451", "\u0435").replace(/[\u0430-\u044f]/g, (c) => LATIN[c.charCodeAt(0) - 0x430]!.replace(".", ""));
  return latin.replace(/[^a-z0-9]+/g, "-").slice(0, 50).replace(/^-+|-+$/g, "") || "changes";
}

const inside = (dir: string | undefined) => (dir ? t(" в папке {0}", dir) : "");

export function fixText(number: number, name: string, log: string, dir?: string): string {
  const tail = log.trimEnd().split("\n").slice(-60).join("\n").slice(-4000);
  const output = tail && `\n\n\`\`\`\n${tail}\n\`\`\``;
  return t("Проверка «{0}» в PR #{1}{2} упала. Найди причину и почини.", name, number, inside(dir)) + output;
}

export function remarksText(pull: Pull, dir?: string): string {
  const open = pull.remarks.filter((r) => !r.resolved).map((r, n) => {
    const place = r.place ? `, ${dir ? `${dir}/` : ""}${r.place[0]}${r.place[1] ? `:${r.place[1]}` : ""}` : "";
    return `${n + 1}. ${r.author}${place}\n${r.text}`;
  });
  return `${t("Разберись с замечаниями в PR #{0}{1}.", pull.number, inside(dir))}\n\n${open.join("\n\n")}`;
}
