import assert from "node:assert/strict";
import { test } from "node:test";
import { free, names, renamed, takeKeys } from "../src/keys.ts";
import cases from "./keys.json" with { type: "json" };

const chars = (length: number) => "aB3dE5gH7jK9mN1pQ2rS4tU6vW8xY0z".repeat(3).slice(0, length);
const KEYS: Record<string, string> = {
  openrouter: `sk-or-v1-${"0123456789abcdef".repeat(4)}`,
  github: `ghp_${chars(36)}`,
  github2: `ghp_9${chars(35)}`,
  groq: `gsk_${chars(52)}`,
  google: `AIza${chars(35)}`,
};

test("keys leave their names in a pasted text", () => {
  for (const { text, out, keys = [] } of cases) {
    const full = text.replace(/\{(\w+)\}/g, (all, name) => KEYS[name] ?? all);
    const taken = takeKeys(full);
    assert.equal(taken.text, out ?? full);
    assert.deepEqual(taken.keys.map((key) => `${key.name} ${key.site}`), keys, text);
  }
});

test("a key that is there already keeps its name", () => {
  const known = new Map([["GITHUB_TOKEN", KEYS.github2!], ["OWN", KEYS.github!]]);
  assert.deepEqual(takeKeys(KEYS.github!, known), { text: "@secret:OWN", keys: [] });
  assert.equal(takeKeys(`ghp_8${chars(35)}`, known).text, "@secret:GITHUB_TOKEN_2");
});

test("text that is almost a key is read in time", () => {
  const started = performance.now();
  takeKeys("-----BEGIN PRIVATE KEY-----\n".repeat(20_000) + " ".repeat(500_000) + "\n" + "A_KEY = ".repeat(50_000));
  assert.ok(performance.now() - started < 2000);
});

test("a name is told from a longer one", () => {
  assert.equal(names("@secret:KEY_2 @secret:KEY-2", "KEY"), false);
  assert.equal(renamed("@secret:KEY @secret:KEY_2", "KEY", "$&"), "$& @secret:KEY_2");
  assert.equal(free("KEY", (name) => name !== "KEY_3"), "KEY_3");
});
