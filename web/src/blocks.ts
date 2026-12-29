const FENCE = /^ {0,3}(`{3,}(?=[^`]*$)|~{3,})/;
const ITEM = /^ {0,3}(?:[-+*]|\d{1,9}[.)])(?:\s|$)/;
const DEFINITION = /^ {0,3}\[(?!\^)(?:\\.|[^\\\]])+\]:[ \t]*(?:<[^<>]*>|[^<\s]\S*)(?:[ \t]+(?:"[^"]*"|'[^']*'|\([^()]*\)))?[ \t]*$/;

export function blocks(text: string): { parts: string[]; defs: string } {
  const lines = text.split("\n");
  const parts: string[] = [];
  const defs: string[] = [];
  let start = 0;
  let fence = "";
  let blank = true;
  let defined = false;
  let list = false;
  let html = false;
  lines.forEach((line, at) => {
    if (fence) {
      const end = line.trim();
      if (end.startsWith(fence) && end === end[0]!.repeat(end.length)) fence = "";
      return;
    }
    if (!line.trim()) return void (blank = true);
    // Raw HTML may run over blank lines, so nothing after it is cut.
    if (blank && at > start && !html && !/^\s/.test(line) && !(list && ITEM.test(line))) {
      parts.push(lines.slice(start, at).join("\n"));
      start = at;
      list = false;
    }
    defined = (blank || defined) && DEFINITION.test(line);
    if (defined) defs.push(line);
    blank = false;
    list ||= ITEM.test(line);
    html ||= /^ {0,3}</.test(line);
    fence = FENCE.exec(line.replace(/^\s*(?:[-+*]|\d{1,9}[.)])\s+/, ""))?.[1] ?? "";
  });
  parts.push(lines.slice(start).join("\n"));
  return { parts, defs: defs.length ? `${defs.join("\n")}\n\n` : "" };
}
