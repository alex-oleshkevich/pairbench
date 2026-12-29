import assert from "node:assert/strict";
import { test } from "node:test";
import { fold, pairs, parse } from "../src/DiffParse.ts";

test("new, deleted, renamed, binary, odd names and no newline", () => {
  const files = parse(`diff --git a/new file.txt b/new file.txt
new file mode 100644
index 0000000..1111111
--- /dev/null
+++ b/new file.txt\t
@@ -0,0 +1,2 @@
+one
+++ not a header
\\ No newline at end of file
diff --git a/gone b/gone
deleted file mode 100644
--- a/gone
+++ /dev/null
@@ -1 +0,0 @@
--- still content
diff --git a/old name b/new name
similarity index 100%
rename from old name
rename to new name
diff --git "a/\\321\\204 \\"x\\".bin" "b/\\321\\204 \\"x\\".bin"
index 1..2 100644
Binary files "a/\\321\\204 \\"x\\".bin" and "b/\\321\\204 \\"x\\".bin" differ
diff --git i/run.sh w/run.sh
old mode 100644
new mode 100755
`);
  assert.deepEqual(files.map((f) => [f.path, f.status, f.binary, f.added, f.removed]), [
    ["new file.txt", "added", false, 2, 0],
    ["gone", "deleted", false, 0, 1],
    ["new name", "renamed", false, 0, 0],
    ['ф "x".bin', "modified", true, 0, 0],
    ["run.sh", "modified", false, 0, 0],
  ]);
  assert.equal(files[0]!.lines[1]!.text, "++ not a header");
  assert.equal(files[0]!.lines[1]!.noeol, true);
  assert.equal(files[2]!.from, "old name");
});

const long = parse(`diff --git a/a b/a
--- a/a
+++ b/a
@@ -1,21 +1,21 @@
${" x\n".repeat(10)}-was
+is
${" y\n".repeat(10)}`)[0]!;

test("long unchanged runs fold with three lines at each edge", () => {
  const shown = fold(long.lines, new Set());
  assert.deepEqual(shown.filter((r) => "from" in r), [{ from: 3, to: 7 }, { from: 15, to: 19 }]);
  assert.equal(shown.length, 3 + 1 + 3 + 2 + 3 + 1 + 3);
  assert.equal(fold(long.lines, new Set(["n1"])).filter((r) => "from" in r).length, 1);
  assert.equal(fold(long.lines, new Set(), (l) => l.new === 5).filter((r) => "from" in r).length, 1);
});

test("removed and added lines stand side by side", () => {
  const rows = pairs(long.lines, fold(long.lines, new Set()));
  assert.ok(rows.some((r) => "left" in r && r.left === 10 && r.right === 11));
});

test("separate hunks keep their numbers", () => {
  const [file] = parse("diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -40,2 +41,2 @@ fn x\n a\n-b\n+c\n");
  assert.deepEqual(file!.lines.map((l) => [l.kind, l.old, l.new]), [["@", 0, 0], [" ", 40, 41], ["-", 41, 0], ["+", 0, 42]]);
});
