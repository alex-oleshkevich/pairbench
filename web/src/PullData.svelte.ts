import { askSession } from "./api";
import type { PullInfo, Row } from "./wire";

/** Outlives the panel, so that another tab loses neither what was typed nor what is still going on. */
class Panel {
  info = $state.raw<PullInfo | null>(null);
  /** Why the last reading failed. */
  lost = $state("");
  loading = $state(false);
  busy = $state("");
  failed = $state.raw<{ at: string; text: string } | null>(null);
  draft = $state({
    title: null as string | null,
    body: "",
    branch: null as string | null,
    base: null as string | null,
    draft: false,
    all: true,
    message: null as string | null,
  });
  answers = $state<Record<string, string>>({});
  #asked = 0;
  readonly dir: string | undefined;

  constructor(dir: string | undefined) {
    this.dir = dir;
  }

  async load(row: Row) {
    const asked = ++this.#asked;
    this.loading = true;
    try {
      const info = await askSession(row, "pull", null, this.dir);
      if (asked !== this.#asked) return;
      this.info = info;
      this.lost = "";
    } catch (error) {
      if (asked !== this.#asked) return;
      this.lost = (error as Error).message;
    }
    this.loading = false;
  }

  async act(at: string, row: Row, job: () => Promise<unknown>) {
    if (this.busy) return;
    this.busy = at;
    this.failed = null;
    try {
      await job();
    } catch (error) {
      this.failed = { at, text: (error as Error).message };
    }
    await this.load(row);
    this.busy = "";
  }
}

export type { Panel };

const panels = new Map<string, Panel>();

export function panelOf(session: string, dir: string | undefined): Panel {
  const key = dir ? `${session}:${dir}` : session;
  let panel = panels.get(key);
  if (!panel) panels.set(key, (panel = new Panel(dir)));
  return panel;
}
