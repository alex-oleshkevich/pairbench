import type { Component } from "svelte";
import type { Attached } from "./attach";
import { SvelteMap, SvelteSet } from "svelte/reactivity";
import type { Head, Row, Sources } from "./wire";

export type Tab = "files" | "terminal" | "browser" | "device" | "pull" | "side";
export type Screen = "reviews" | "issues" | "docs" | "flows";

function kept<T>(name: string, first: T): T {
  try {
    return JSON.parse(localStorage.getItem(`pairbench.${name}`) ?? "null") ?? first;
  } catch {
    return first;
  }
}

/** What is open on this device. */
class View {
  sidebar = $state(kept("sidebar", true));
  work = $state(kept("work", !globalThis.matchMedia?.("(720px <= width < 1000px)").matches));
  /** The part of the width that the agent takes, in percent. */
  split = $state(kept("split", 42));
  tab = $state<Tab>("files");
  /** On a phone only one part has room. */
  part = $state<"agent" | "work">("agent");
  /** The extra folder that the files and the PR of a session are about. */
  dirs = new SvelteMap<string, string>();
  listing = $state<"changed" | "all" | "artifacts">("changed");
  settings = $state<string | null>(null);
  palette = $state(false);
  composing = $state(false);
  rewrite = $state.raw<{ session: string; item: string; files: boolean; text: string; attached: Attached[] } | null>(null);
  screen = $state<Screen | null>(null);
  project = $state(kept("project", ""));
  sources = new SvelteMap<string, Sources>();
  /** A place in a file that something asked to show. */
  file = $state.raw<{ path: string; line?: number } | null>(null);
  /** Text that something wants in the message box. */
  insert = $state.raw<{ session: string; text: string; files?: Attached[]; fresh?: File[] } | null>(null);
  /** A pasted key for the card that asks for one. */
  key = $state.raw<{ session: string; request: string; value: string } | null>(null);
  /** Commands of the project that wait for a terminal. */
  run = $state.raw<{ session: string; command: string } | null>(null);

  news = new SvelteSet<Tab>();

  sees(tab: Tab) {
    return this.work && this.tab === tab && (this.part === "work" || !matchMedia("(width < 720px)").matches);
  }

  mark(tab: Tab) {
    if (!this.sees(tab)) this.news.add(tab);
  }

  keep(name: "sidebar" | "work" | "split" | "project") {
    localStorage.setItem(`pairbench.${name}`, JSON.stringify(this[name]));
  }

  toggle(name: "sidebar" | "work") {
    this[name] = !this[name];
    this.keep(name);
  }

  show(tab: Tab) {
    this.screen = null;
    this.tab = tab;
    this.work = true;
    this.part = "work";
    this.keep("work");
  }

  recall(session: string) {
    this.tab = (sessionStorage.getItem(`pairbench.tab.${session}`) as Tab | null) ?? "files";
  }

  folder(session: string, meta: Head["meta"] | undefined) {
    const chosen = this.dirs.get(session);
    return meta?.id === session && meta.extra.some((e) => e.dir === chosen) ? chosen : undefined;
  }

  openFile(path: string, line?: number) {
    this.file = { path, line };
    this.show("files");
  }
}

export const view = new View();
export type Panel = Component<{ row: Row }>;
