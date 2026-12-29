import assert from "node:assert/strict";
import { test } from "node:test";
import { mentions } from "../src/mention.ts";
import { nested } from "../src/nest.ts";
import type { Row } from "../src/wire.ts";

const row = (id: string, updated: number, parent: string | null = null) => ({ id, updated, parent }) as Row;

test("children stand below their parent, which the newest of them moves up", () => {
  const rows = [row("lone", 5), row("parent", 1), row("child", 9, "parent"), row("orphan", 3, "gone"), row("grandchild", 2, "child")];
  const shown = nested(rows).map(([r, depth]) => `${depth} ${r.id}`);
  assert.deepEqual(shown, ["0 parent", "1 child", "2 grandchild", "0 lone", "0 orphan"]);
});

test("mentions are found, and file names are not mentions", () => {
  assert.deepEqual(mentions("see @terminal, @pr and @pr:12. Then @pr."), [["@terminal", "terminal"], ["@pr", { pull: null }], ["@pr:12", { pull: 12 }]]);
  assert.deepEqual(mentions("@prettier.config @pr/a.ts @terminal.md a@pr"), []);
});
