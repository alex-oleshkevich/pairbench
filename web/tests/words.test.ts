import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { test } from "node:test";

const src = new URL("../src/", import.meta.url);
const read = (name: string) => readFileSync(new URL(name, src), "utf8");
const files = readdirSync(src).filter((name) => /\.(svelte|ts)$/.test(name));
const EN: Record<string, string> = Object.assign({}, ...["a", "b", "c"].map((name) => JSON.parse(read(`en/${name}.json`))));

test("every Russian text goes through t and has English words", () => {
  const missing: string[] = [];
  const bare: string[] = [];
  for (const name of files) {
    let text = read(name).replace(/<!--[\s\S]*?-->/g, "").replace(/\/\*[\s\S]*?\*\//g, "").replace(/(^|\s)\/\/ .*$/gm, "$1");
    text = text.replace(/\bt\(\s*("(?:[^"\\]|\\.)*")/g, (_, key) => {
      if (!(JSON.parse(key) in EN)) missing.push(`${name}: ${key}`);
      return "";
    });
    text = text.replace(/\bmany\([^"]*("[^"]*"), ("[^"]*"), ("[^"]*")/g, (_, ...words) => {
      const key = words.slice(0, 3).map((w) => JSON.parse(w)).join("|");
      if (!(key in EN)) missing.push(`${name}: ${key}`);
      return "";
    });
    for (const line of text.split("\n")) if (/[А-Яа-яЁё]/.test(line)) bare.push(`${name}: ${line.trim()}`);
  }
  assert.deepEqual(missing, []);
  assert.deepEqual(bare, []);
});

test("English words keep the places of the values", () => {
  const places = (text: string) => [...new Set(text.match(/\{\d\}/g))].sort();
  for (const [ru, en] of Object.entries(EN)) {
    assert.deepEqual(places(en), places(ru), ru);
    assert.doesNotMatch(en, /[А-Яа-яЁё·—]/, ru);
  }
});
