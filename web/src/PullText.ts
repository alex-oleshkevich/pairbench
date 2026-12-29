import type { Pull } from "./wire";

const RU = "абвгдежзийклмнопрстуфхцчшщъыьэюя";
const LATIN = "a b v g d e zh z i y k l m n o p r s t u f h ts ch sh sch . y . e yu ya".split(" ");

export function slug(title: string): string {
  const latin = title.toLowerCase().replaceAll("ё", "е").replace(/[а-я]/g, (c) => LATIN[RU.indexOf(c)]!.replace(".", ""));
  return latin.replace(/[^a-z0-9]+/g, "-").slice(0, 50).replace(/^-+|-+$/g, "") || "changes";
}

const inside = (dir: string | undefined) => (dir ? ` в папке ${dir}` : "");

export function fixText(number: number, name: string, log: string, dir?: string): string {
  const tail = log.trimEnd().split("\n").slice(-60).join("\n").slice(-4000);
  const output = tail && `\n\n\`\`\`\n${tail}\n\`\`\``;
  return `Проверка «${name}» в PR #${number}${inside(dir)} упала. Найди причину и почини.${output}`;
}

export function remarksText(pull: Pull, dir?: string): string {
  const open = pull.remarks.filter((r) => !r.resolved).map((r, n) => {
    const place = r.place ? `, ${dir ? `${dir}/` : ""}${r.place[0]}${r.place[1] ? `:${r.place[1]}` : ""}` : "";
    return `${n + 1}. ${r.author}${place}\n${r.text}`;
  });
  return `Разберись с замечаниями в PR #${pull.number}${inside(dir)}.\n\n${open.join("\n\n")}`;
}
