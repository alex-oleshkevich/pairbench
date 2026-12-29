export interface Line { kind: " " | "+" | "-" | "@"; old: number; new: number; text: string; noeol?: boolean }
export interface DiffFile {
  path: string;
  from?: string;
  status: "added" | "deleted" | "renamed" | "modified";
  binary: boolean;
  lines: Line[];
  added: number;
  removed: number;
}

const ESCAPES: Record<string, number> = { a: 7, b: 8, t: 9, n: 10, v: 11, f: 12, r: 13 };

/** A name as git writes it, which quotes unusual ones like a C string with bytes in octal. */
function name(written: string): string {
  if (!written.startsWith('"')) return written.replace(/\t$/, "");
  const bytes: number[] = [];
  const encoder = new TextEncoder();
  for (const [, octal, escaped, plain] of written.slice(1, written.lastIndexOf('"')).matchAll(/\\([0-7]{3})|\\(.)|([^\\]+)/g)) {
    if (octal) bytes.push(parseInt(octal, 8));
    else if (escaped) bytes.push(ESCAPES[escaped] ?? escaped.charCodeAt(0));
    else bytes.push(...encoder.encode(plain));
  }
  return new TextDecoder().decode(new Uint8Array(bytes));
}

const bare = (written: string) => name(written).replace(/^[abciow]\//, "");

/** The name from `diff --git a/x b/x`, the only place that has it for binary files and modes. */
function headed(rest: string): string {
  for (let at = rest.indexOf(" "); at >= 0; at = rest.indexOf(" ", at + 1)) {
    const right = bare(rest.slice(at + 1));
    if (bare(rest.slice(0, at)) === right) return right;
  }
  return bare(rest.slice(rest.lastIndexOf(" ") + 1));
}

export function parse(text: string): DiffFile[] {
  const files: DiffFile[] = [];
  let file: DiffFile | undefined;
  let old = 0, now = 0, oldLeft = 0, nowLeft = 0;
  for (const line of text.split("\n")) {
    if (file && (oldLeft > 0 || nowLeft > 0) && !line.startsWith("\\")) {
      const kind = line[0] === "+" || line[0] === "-" ? line[0] : " ";
      file.lines.push({ kind, old: kind === "+" ? 0 : old, new: kind === "-" ? 0 : now, text: line.slice(1) });
      if (kind !== "+") { old++; oldLeft--; }
      if (kind !== "-") { now++; nowLeft--; }
      if (kind === "+") file.added++;
      if (kind === "-") file.removed++;
      continue;
    }
    if (line.startsWith("diff --git ")) {
      file = { path: headed(line.slice(11)), status: "modified", binary: false, lines: [], added: 0, removed: 0 };
      files.push(file);
      oldLeft = nowLeft = 0;
    } else if (!file) continue;
    else if (line.startsWith("\\")) {
      const last = file.lines.at(-1);
      if (last) last.noeol = true;
    } else if (line.startsWith("@@ ")) {
      const at = /^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@/.exec(line);
      if (!at) continue;
      [old, oldLeft, now, nowLeft] = [Number(at[1]), Number(at[2] ?? 1), Number(at[3]), Number(at[4] ?? 1)];
      if (old > 1 || now > 1) file.lines.push({ kind: "@", old: 0, new: 0, text: line });
    } else if (line.startsWith("new file mode")) file.status = "added";
    else if (line.startsWith("deleted file mode")) file.status = "deleted";
    else if (line.startsWith("rename from ")) [file.status, file.from] = ["renamed", name(line.slice(12))];
    else if (line.startsWith("rename to ")) file.path = name(line.slice(10));
    else if (line.startsWith("+++ ") && line !== "+++ /dev/null") file.path = bare(line.slice(4));
    else if (line.startsWith("Binary files ") || line === "GIT binary patch") file.binary = true;
  }
  return files;
}

export const keyOf = (line: Line) => (line.new ? `n${line.new}` : `o${line.old}`);

export type Shown = { at: number } | { from: number; to: number };

export function fold(lines: Line[], open: ReadonlySet<string>, keep: (line: Line) => boolean = () => false): Shown[] {
  const shown: Shown[] = [];
  const same = (line: Line | undefined) => line?.kind === " " && !keep(line);
  for (let i = 0; i < lines.length; ) {
    let end = i;
    while (same(lines[end])) end++;
    const folded = end - i > 8 && !open.has(keyOf(lines[i]!));
    for (let at = i; at < Math.max(end, i + 1); at++) {
      if (folded && at === i + 3) {
        shown.push({ from: at, to: end - 3 });
        at = end - 3;
      }
      shown.push({ at });
    }
    i = Math.max(end, i + 1);
  }
  return shown;
}

export type Pair = { left: number | null; right: number | null } | { from: number; to: number };

export function pairs(lines: Line[], shown: Shown[]): Pair[] {
  const all: Pair[] = [];
  let gone: number[] = [], come: number[] = [];
  const flush = () => {
    for (let i = 0; i < Math.max(gone.length, come.length); i++) all.push({ left: gone[i] ?? null, right: come[i] ?? null });
    gone = [];
    come = [];
  };
  for (const row of shown) {
    const kind = "at" in row ? lines[row.at]!.kind : null;
    if ("at" in row && kind === "-") {
      if (come.length) flush();
      gone.push(row.at);
    } else if ("at" in row && kind === "+") come.push(row.at);
    else {
      flush();
      all.push("at" in row ? { left: row.at, right: row.at } : row);
    }
  }
  flush();
  return all;
}
