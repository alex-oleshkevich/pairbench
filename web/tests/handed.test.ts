import assert from "node:assert/strict";
import { test } from "node:test";
import { cards, handed } from "../src/handed.ts";
import type { Item } from "../src/wire.ts";

const call = (id: string, input: object, more = {}) => ({ id, kind: "tool", name: "pairbench · artifact", title: "", tool: "other", status: "done", input, ...more }) as Item;
const shown = (...items: Item[]) => [...cards(items.map((item) => ({ id: item.id, handed: handed(item) })))];

test("only the last version of an artifact has a card", () => {
  const first = call("1", { action: "put", path: "out/app.apk" });
  const other = call("2", { arguments: { action: "put", path: "/tmp/x.html", name: "report.html" } });
  const second = call("3", { action: "put", path: "app.apk" });
  assert.deepEqual(shown(first, other), [["1", "app.apk"], ["2", "report.html"]]);
  assert.deepEqual(shown(first, other, second), [["2", "report.html"], ["3", "app.apk"]]);
  assert.deepEqual(shown(first, other, call("4", { action: "delete", name: "app.apk" })), [["2", "report.html"]]);
});

test("what was not handed over has no card", () => {
  const put = { action: "put", path: "a.txt" };
  for (const more of [{ status: "running" }, { status: "failed" }, { status: "declined" }, { parent: "9" }, { name: "other · artifact" }]) assert.equal(handed(call("1", put, more)), "");
  assert.equal(handed(call("1", { action: "list" })), "");
  assert.equal(handed(call("1", { action: "put" })), "");
});
