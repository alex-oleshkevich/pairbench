import type { Component } from "svelte";
import type { Row } from "./wire";

export type Tab = "files" | "terminal" | "browser" | "device" | "pull";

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
  work = $state(kept("work", true));
  /** The part of the width that the agent takes, in percent. */
  split = $state(kept("split", 42));
  tab = $state<Tab>("files");
  /** On a phone only one part has room. */
  part = $state<"agent" | "work">("agent");
  settings = $state<string | null>(null);
  palette = $state(false);
  /** A place in a file that something asked to show. */
  file = $state.raw<{ path: string; line?: number } | null>(null);
  /** Text that something wants in the message box. */
  insert = $state.raw<{ session: string; text: string; images?: string[] } | null>(null);
  /** Commands of the project that wait for a terminal. */
  run = $state.raw<{ session: string; command: string } | null>(null);

  keep(name: "sidebar" | "work" | "split") {
    localStorage.setItem(`pairbench.${name}`, JSON.stringify(this[name]));
  }

  toggle(name: "sidebar" | "work") {
    this[name] = !this[name];
    this.keep(name);
  }

  show(tab: Tab) {
    this.tab = tab;
    this.work = true;
    this.part = "work";
    this.keep("work");
  }

  openFile(path: string, line?: number) {
    this.file = { path, line };
    this.show("files");
  }
}

export const view = new View();
export type Panel = Component<{ row: Row }>;
