import assert from "node:assert/strict";
import { test } from "node:test";
import { answered, arrows, named, asksOnly, flowNews, localOnly, newsRun, planFile, projectName, ready, refusal, reply, review, shelf, sideStart, stopped, written } from "../src/rules.ts";
import type { FlowRun, Item, Row, Worker } from "../src/wire.ts";

const row = (more: Partial<Row>) => ({ state: "ready", archived: false, folder: null, ...more }) as Row;

test("a session that waits is shown, done or put off", () => {
  const later = "later:2000";
  assert.equal(shelf(row({ archived: true }), 0), "done");
  assert.equal(shelf(row({ folder: later }), 1_000_000), "later");
  assert.equal(shelf(row({ folder: later }), 3_000_000), null);
  assert.equal(shelf(row({ state: "waiting", archived: true, folder: later }), 0), null);
  assert.equal(shelf(row({ state: "waiting", archived: true, folder: "pinned" }), 0), "pinned");
});

test("a session with a command behind it is not done", () => {
  assert.equal(ready(row({ commands: 1 })), false);
  assert.equal(ready(row({})), true);
});

test("an address of this computer only gets no code for a phone", () => {
  assert.deepEqual(localOnly("http://127.0.0.1:4100"), { port: "4100" });
  assert.deepEqual(localOnly("http://[::1]:4270"), { port: "4270" });
  assert.equal(localOnly("https://pc.tail.ts.net"), null);
});

test("the answer about folders leaves a field that was typed in", () => {
  assert.equal(answered("~", "~", "/home/a"), "/home/a");
  assert.equal(answered("/home/a/proj", "~", "/home/a"), "/home/a/proj");
});

test("only what changes nothing is asked again after the link is lost", () => {
  assert.ok(asksOnly("later", { session: "s", what: null }));
  assert.ok(!asksOnly("later", { session: "s", what: [1, "x"] }));
  assert.ok(!asksOnly("commit", "message"));
  assert.ok(asksOnly("about", { what: { doc: "a.md" } }));
  assert.ok(!asksOnly("about", { what: { close: "1" } }));
});

test("projects of one name are told apart by the worker", () => {
  const workers = [{ name: "pc", projects: ["/a/shop"] }, { name: "laptop", projects: ["/b/shop", "/b/site"] }] as Worker[];
  assert.equal(projectName("/b/shop", "laptop", workers), "shop · laptop");
  assert.equal(projectName("/b/site", "laptop", workers), "site");
});

test("what the person stopped is no error, and a plan is no file of the session", () => {
  const tool = (status: string, output = "") => ({ status, output }) as Extract<Item, { kind: "tool" }>;
  assert.ok(stopped(tool("failed", "[Request interrupted by user for tool use]")));
  assert.ok(!stopped(tool("failed", "exit 1")));
  assert.ok(planFile("/home/a/.claude/plans/x.md"));
  assert.ok(!planFile("/home/a/shop/.claude/settings.json"));
});

test("a workflow that newly waits or failed is told once", () => {
  const worker = (waiting: number, failed: number) => ({ waiting, failed }) as Worker;
  assert.equal(flowNews(worker(0, 0), worker(1, 0)), "waiting");
  assert.equal(flowNews(worker(0, 0), worker(0, 1)), "failed");
  assert.equal(flowNews(worker(1, 1), worker(1, 0)), null);
  assert.equal(flowNews(undefined, worker(1, 1)), null);
});

test("the news of a workflow is about its last run in that state", () => {
  const run = (id: string, state: FlowRun["state"], since: number, to?: number) => ({ id, state, since, done: to ? [{ to }] : [] }) as unknown as FlowRun;
  const runs = [run("late", "failed", 1, 9), run("early", "failed", 5, 6), run("asks", "waiting", 7), run("broken", "interrupted", 8), run("goes", "running", 10), { ...run("known", "failed", 11), seen: true }];
  assert.equal(newsRun(runs, "failed")?.id, "late");
  assert.equal(newsRun(runs, "waiting")?.id, "broken");
  assert.equal(newsRun([], "failed"), undefined);
});

test("a side chat begins after what it took over", () => {
  const entries = (...started: number[]) => started.map((at) => ({ item: { started: at } as Item }));
  assert.equal(sideStart(entries(1000, 2000, 9000), 5), 2);
  assert.equal(sideStart(entries(1000, 2000), 5), 2);
  assert.equal(sideStart(entries(9000), 5), null);
});

test("arrows, Home and End move between tabs and leave other keys alone", () => {
  let focused = -1;
  const tabs = [0, 1, 2].map((n) => ({ focus: () => (focused = n) }));
  const press = (key: string, at: number) => {
    focused = -1;
    arrows({ key, target: tabs[at], currentTarget: { querySelectorAll: () => tabs }, preventDefault() {} } as unknown as KeyboardEvent);
    return focused;
  };
  assert.deepEqual([press("ArrowRight", 2), press("ArrowLeft", 0), press("Home", 2), press("End", 0), press("Enter", 1)], [0, 2, 0, 2, -1]);
});

test("a session in a message is called by its title, an unknown one stays", () => {
  assert.equal(named("see @session:a-1 and @session:b", new Map([["a-1", { title: "Mend the door" }]])), "see @Mend the door and @session:b");
});

test("a call that was not let run shows what the person said, not the words of the CLI", () => {
  const tool = (status: string, output: string) => ({ kind: "tool", status, output }) as Extract<Item, { kind: "tool" }>;
  const cut = "The user doesn't want to proceed with this tool use. The tool use was rejected.";
  assert.equal(stopped(tool("failed", cut)), true);
  assert.equal(refusal(cut), true);
  assert.equal(reply(tool("declined", "The user declined this and said: add a third step")), "add a third step");
  assert.equal(reply(tool("declined", "The user wants changes to the plan: shorter")), "shorter");
  assert.equal(reply(tool("declined", "The user declined this. Ask before trying another way.")), null);
});

test("messages that Pairbench writes are known", () => {
  assert.deepEqual(written("Continue where you left off."), { line: "Continue where you left off.", more: false });
  assert.deepEqual(written("Pull request #11 needs work. It has conflicts with main."), { line: "Pull request #11 needs work.", more: true });
  assert.equal(written("Continue. And add a test."), null);
});

test("a review is a list, or stays text when a line is no finding", () => {
  const line = '{"place":"a.py:3","level":"high","title":"t"}';
  const whole = review(`Two bugs.\n\n\`\`\`findings\n${line}\n\`\`\`\n`)!;
  assert.deepEqual([whole.list, whole.complete], [[{ place: "a.py:3", level: "high", title: "t", fix: "" }], true]);
  assert.equal(review(`\`\`\`findings\n${line}\n{"pla`)!.complete, false);
  assert.equal(review(`\`\`\`findings\n${line}\nno\n\`\`\``), null);
  assert.deepEqual(review("\`\`\`findings\n\`\`\`")!.list, []);
  assert.deepEqual(review('\`\`\`findings\n{"pla')!.list, []);
});
