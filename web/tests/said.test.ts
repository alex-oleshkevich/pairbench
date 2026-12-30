import assert from "node:assert/strict";
import { test } from "node:test";
import { plain, translator } from "../src/said.ts";

const said = translator([
  ["Stopped", "Остановлено"],
  ["Side chat: {0}", "Боковой чат: {0}"],
  ["{0} (copy)", "{0} (копия)"],
  ["No {0} in {1} (yet).", "В {1} пока нет {0}."],
  ["Not done. {0}", "Не сделано. {0}"],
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
  assert.equal(said("“ls” failed:\nStopped\nx"), "«ls» упал:\nОстановлено\nx");
});

test("marks that reorder a command are shown", () => {
  assert.equal(plain("rm \u202etxt.a\nls"), "rm ⟨U+202E⟩txt.a\nls");
});
