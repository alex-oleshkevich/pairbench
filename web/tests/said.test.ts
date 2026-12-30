import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { plain, translator } from "../src/said.ts";

const said = translator([
  ["Stopped", "Остановлено"],
  ["Side chat: {0}", "Боковой чат: {0}"],
  ["{0} (copy)", "{0} (копия)"],
  ["No {0} in {1} (yet).", "В {1} пока нет {0}."],
  ["Not done. {0}", "Не сделано. {0!}"],
  ["no start of {0}", "{0} не запущен"],
  ["no start of {0} in {1}: {2}", "{0} не запущен в {1}: {2!}"],
  ["{0} is busy", "{0} занят"],
  ["“{0}” failed:\n{1}", "«{0}» упал:\n{1}"],
]);

test("server texts are said in Russian, others stay", () => {
  assert.equal(said("Stopped"), "Остановлено");
  assert.equal(said("Stopped."), "Stopped.");
  assert.equal(said("Side chat: a\nb"), "Боковой чат: a\nb");
  assert.equal(said("Fix $& (copy)"), "Fix $& (копия)");
  assert.equal(said("No main in a.b (yet)."), "В a.b пока нет main.");
  assert.equal(said("No main in ab (yet)!"), "No main in ab (yet)!");
  assert.equal(said("Not done. Box is busy"), "Не сделано. Box занят");
  assert.equal(said("Stopped\nBox is busy"), "Остановлено\nBox занят");
  assert.equal(said("“ls” failed:\nStopped\nx"), "«ls» упал:\nStopped\nx");
  assert.equal(said("Side chat: Stopped"), "Боковой чат: Stopped");
  assert.equal(said("Not done. no start of sh in /a: Stopped"), "Не сделано. sh не запущен в /a: Остановлено");
  assert.equal(said("Not done. ".repeat(9999) + "Stopped").slice(0, 60), "Не сделано. ".repeat(4) + "Not done. No");
});

test("what the server adds to a title is said without the title", () => {
  const all = translator(JSON.parse(readFileSync(new URL("../../words/said.ru.json", import.meta.url), "utf8")));
  assert.equal(all("Side chat: "), "Боковой чат: ");
  assert.equal(all(" (copy)"), "Копия: ");
});

test("marks that reorder a command are shown", () => {
  assert.equal(plain("rm \u202etxt.a\nls"), "rm ⟨U+202E⟩txt.a\nls");
});
