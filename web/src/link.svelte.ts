import { SvelteMap } from "svelte/reactivity";
import { attachedTo, carried, keepAttached, names } from "./attach";
import { Copy } from "./copy.svelte";
import { freshIn } from "./fresh";
import { view } from "./view.svelte";
import type { Do, FromClient, NewSession, Place, Prompt, Result, Row, Step, Switch, ToClient, What, Worker } from "./wire";
import { said, t, titled } from "./words";

const KEY = "pairbench.key";
const OUTBOX = "pairbench.outbox";
/** A code that is not spent yet: a phone drops the page while another app is open. */
export const PAIR = "pairbench.pair";
/** Of this tab only, so that a reload stays where it was. */
const OPEN = "pairbench.open";
/** The host says something every ten seconds. */
const SILENCE = 25_000;
/** Only the last piece of a large message is shorter. */
const PIECE = 32 * 1024;
const LONGEST_PAUSE = 1_000;
const COPIES = 10;
export const NEW_DRAFT = "pairbench.new";

interface Command {
  id: string;
  worker: string;
  what: What;
  /** A message to an agent, which is shown until it comes back in the conversation. */
  message?: { session: string; text: string; files?: string[] };
  accepted?: boolean;
  done?: boolean;
  /** It holds a secret, so it goes no further than the memory of this page. */
  secret?: boolean;
}

const given = new URLSearchParams(location.hash.slice(1));

function takeKey(): string {
  const key = given.get("key");
  // They must not stay in the address, which people copy.
  if (location.hash) history.replaceState(null, "", location.pathname);
  if (key) localStorage.setItem(KEY, key);
  return key ?? localStorage.getItem(KEY) ?? "";
}

function stored(): Command[] {
  try {
    return JSON.parse(localStorage.getItem(OUTBOX) ?? "[]");
  } catch {
    localStorage.removeItem(OUTBOX);
    return [];
  }
}

function promptOf(what: What): Prompt | undefined {
  if (!("ask" in what)) return;
  if ("create" in what.ask) return what.ask.create[1];
  if ("to" in what.ask) {
    const to = what.ask.to[1];
    if (typeof to === "object" && "submit" in to) return to.submit.prompt;
  }
}

class Link {
  state: "connecting" | "open" | "refused" = $state("connecting");
  workers = new SvelteMap<string, Worker>();
  rows = new SvelteMap<string, Row>();
  /** The session on screen. */
  current: string | null = $state(null);
  copy: Copy = $state.raw(new Copy());
  /** The side chat in the working area of the session on screen. */
  beside: string | null = $state(null);
  besideCopy: Copy = $state.raw(new Copy());
  /** Hears of a row that changes while connected. */
  heard: ((row: Row, old: Row | undefined) => void) | null = null;
  commands: Command[] = $state.raw([]);
  version = $state("");
  heardWorker: ((worker: Worker, old: Worker | undefined) => void) | null = null;
  problem: string | null = $state(null);
  /** From a link or a QR code that lets this device in. */
  code = given.get("pair") ?? sessionStorage.getItem(PAIR) ?? "";

  #copies = new Map<string, Copy>();
  #answers = new Map<string, (answer: Result) => void>();
  #socket: WebSocket | null = null;
  #pause = 250;
  #silence = 0;
  #retry = 0;
  #key = takeKey();
  /** Texts this window has sent, for those that come back unsent. */
  #mine = new Set<string>();

  constructor() {
    // Those that are done were on their way to the screen, which is read anew.
    this.commands = stored().filter((c) => !c.done);
    for (const c of this.commands) this.#remember(c.what);
    addEventListener("storage", (e) => {
      if (e.key === OUTBOX) this.commands = [...stored(), ...this.commands.filter((c) => c.secret)];
    });
    if (this.code) {
      sessionStorage.setItem(PAIR, this.code);
      this.state = "refused";
    } else this.#connect();
    setInterval(() => this.#send("beat"), 10_000);
    addEventListener("online", () => this.#hurry());
    document.addEventListener("visibilitychange", () => {
      if (!document.hidden) this.#hurry();
    });
  }

  get key() {
    return this.#key;
  }

  useKey(key: string) {
    localStorage.setItem(KEY, key);
    this.#key = key;
    this.state = "connecting";
    this.#connect();
  }

  open(id: string | null) {
    view.screen = null;
    view.composing = false;
    if (id !== this.current) {
      this.beside = null;
      view.news.clear();
      if (view.listing === "artifacts") view.listing = "changed";
      if (id) view.recall(id);
    }
    const row = id ? this.rows.get(id) : undefined;
    if (row) {
      view.project = `${row.worker}\n${row.project}`;
      view.keep("project");
    }
    this.current = id;
    sessionStorage.setItem(OPEN, id ?? "");
    this.copy = id ? this.#copyOfSession(id) : new Copy();
    this.#watch();
    this.#read(id);
  }

  openBeside(id: string | null) {
    this.beside = id;
    if (id) {
      this.besideCopy = this.#copyOfSession(id);
      view.show("side");
    } else if (view.tab === "side") view.tab = "files";
    this.#watch();
    this.#read(id);
  }

  /** Opens the session of a row, which may be a side chat. */
  go(id: string) {
    const main = this.rows.get(id)?.beside;
    this.open(main ?? id);
    if (main) this.openBeside(id);
  }

  #copyOfSession(id: string): Copy {
    const copy = this.#copies.get(id) ?? new Copy();
    this.#copies.delete(id);
    this.#copies.set(id, copy);
    for (const old of this.#copies.keys()) {
      if (this.#copies.size <= COPIES) break;
      if (old !== this.current && old !== this.beside) this.#copies.delete(old);
    }
    return copy;
  }

  #read(id: string | null) {
    if (id && this.rows.get(id)?.unread) this.to(id, { unread: false });
  }

  to(session: string, what: Do, secret = false) {
    const worker = this.rows.get(session)?.worker;
    if (!worker) return;
    const message = typeof what === "object" && "submit" in what ? { session, text: what.submit.prompt.text, files: names(what.submit.prompt.images, what.submit.prompt.context) } : undefined;
    this.#command(worker, { ask: { to: [session, what] } }, message, secret);
  }

  addProject(worker: string, dir: string) {
    this.#command(worker, { ask: { add_space: dir } });
  }

  switchTo(session: string, to: Switch) {
    const worker = this.rows.get(session)?.worker;
    if (worker) this.#command(worker, { own: { switch: { session, to } } });
  }

  /** Answers with the id that the session will have. */
  importTalk(worker: string, file: string): string {
    const session = crypto.randomUUID();
    this.#command(worker, { own: { import: { session, file } } });
    return session;
  }

  async rewind(session: string, item: string, files: boolean) {
    const worker = this.rows.get(session)?.worker;
    if (!worker) throw new Error(t("Сессии больше нет."));
    await this.#answer(this.#command(worker, { own: { rewind: { session, item, files } } }));
  }

  /** Answers with the id of the session, or fails with why there is none. */
  async create(worker: string, session: NewSession, prompt: Prompt): Promise<string> {
    return this.#answer(this.#command(worker, { ask: { create: [session, prompt] } }));
  }

  /** Answers with the id of the new session. */
  async copyOf(session: string, how: "duplicate" | "side_chat"): Promise<string> {
    const worker = this.rows.get(session)?.worker;
    if (!worker) throw new Error(t("Сессии больше нет."));
    return this.#answer(this.#command(worker, { ask: { to: [session, how] } }));
  }

  async #answer(id: string): Promise<string> {
    const answer = await new Promise<Result>((resolve) => this.#answers.set(id, resolve));
    if ("Err" in answer) throw new Error(said(answer.Err));
    return answer.Ok;
  }

  #command(worker: string, what: What, message?: Command["message"], secret = false): string {
    const command: Command = { id: crypto.randomUUID(), worker, what, ...(message && { message }), ...(secret && { secret }) };
    this.#keep([...this.commands, command]);
    this.#remember(what);
    if (this.state === "open") this.#send({ command: { id: command.id, worker, what } });
    return command.id;
  }

  #remember(what: What) {
    const prompt = promptOf(what);
    if (prompt) this.#mine.add(prompt.text);
  }

  /** Puts a message that was not sent back where it was written. */
  #giveBack(session: string | null, prompt: Prompt) {
    const text = prompt.goal ? `/goal ${prompt.goal}` : prompt.text;
    const beside = session === this.beside && view.work && view.tab === "side";
    const shown = session && (session === this.current || beside) && !view.screen && view.settings === null;
    const files = carried(prompt.images, prompt.context);
    if (shown) return void (view.insert = { session, text, files });
    if (session && files.length) {
      const old = attachedTo(session);
      keepAttached(session, [...old, ...files.filter((f) => !old.some((o) => o.path === f.path))]);
    }
    const key = session ? `pairbench.draft.${session}` : NEW_DRAFT;
    const old = localStorage.getItem(key);
    if (!old?.includes(text)) localStorage.setItem(key, old ? `${old}\n\n${text}` : text);
  }

  #keep(commands: Command[]) {
    this.commands = commands;
    localStorage.setItem(OUTBOX, JSON.stringify(commands.filter((c) => !c.secret)));
  }

  #send(message: FromClient) {
    if (this.#socket?.readyState === WebSocket.OPEN) this.#socket.send(JSON.stringify(message));
  }

  #watch() {
    const watch: Record<string, Place> = {};
    for (const id of [this.current, this.beside]) if (id) watch[id] = this.#copyOfSession(id).place;
    this.#send({ watch });
  }

  #hurry() {
    if (this.state === "connecting" && this.#retry) {
      this.#pause = 250;
      this.#connect();
    }
  }

  #connect() {
    clearTimeout(this.#retry);
    this.#retry = 0;
    const socket = new WebSocket(`${location.protocol === "https:" ? "wss" : "ws"}://${location.host}/ws/client`);
    socket.binaryType = "arraybuffer";
    this.#socket = socket;
    this.#listen(socket);
    socket.onopen = () => {
      this.#send({ hello: { token: this.#key } });
      // Without waiting for the list, which costs a round trip on a slow line.
      this.#watch();
    };
    let unpacking: Promise<void> | null = null;
    let pieces: ArrayBuffer[] = [];
    socket.onmessage = ({ data }: MessageEvent<string | ArrayBuffer>) => {
      if (socket !== this.#socket) return;
      this.#listen(socket);
      if (typeof data === "string" && !unpacking) return this.#hear(JSON.parse(data) as ToClient);
      let small: ArrayBuffer[] = [];
      if (typeof data !== "string") {
        pieces.push(data);
        if (data.byteLength === PIECE) return;
        [small, pieces] = [pieces, []];
      }
      const mine: Promise<void> = (unpacking ?? Promise.resolve())
        .then(async () => {
          const text = typeof data === "string" ? data : await new Response(new Blob(small).stream().pipeThrough(new DecompressionStream("gzip"))).text();
          if (socket === this.#socket) this.#hear(JSON.parse(text) as ToClient);
        })
        .catch((error) => {
          console.error(error);
          socket.close();
          this.#lost(socket);
        })
        .finally(() => {
          if (unpacking === mine) unpacking = null;
        });
      unpacking = mine;
    };
    socket.onclose = () => this.#lost(socket);
  }

  #listen(socket: WebSocket) {
    clearTimeout(this.#silence);
    this.#silence = window.setTimeout(() => {
      socket.close();
      // Closing waits for the other side, which may be gone.
      this.#lost(socket);
    }, SILENCE);
  }

  #lost(socket: WebSocket) {
    if (socket !== this.#socket) return;
    this.#socket = null;
    clearTimeout(this.#silence);
    if (this.state === "refused") return;
    this.state = "connecting";
    this.#retry = window.setTimeout(() => this.#connect(), this.#pause);
    this.#pause = Math.min(this.#pause * 2, LONGEST_PAUSE);
  }

  #hear(message: ToClient) {
    if (message === "beat") return;
    if ("list" in message) {
      this.#pause = 250;
      const first = this.state !== "open";
      this.state = "open";
      this.version = message.list.version ?? "";
      const rows = new Map(message.list.sessions.map((row) => [row.id, row]));
      for (const id of this.rows.keys()) if (!rows.has(id)) this.#forget(id);
      for (const row of rows.values()) this.#take(row);
      for (const name of this.workers.keys()) if (!(name in message.list.workers)) this.workers.delete(name);
      for (const worker of Object.values(message.list.workers)) this.workers.set(worker.name, worker);
      if (!first) return;
      const kept = sessionStorage.getItem(OPEN);
      if (!this.current && kept && rows.has(kept)) this.go(kept);
      for (const { id, worker, what, done } of this.commands) if (!done) this.#send({ command: { id, worker, what } });
    } else if ("step" in message) {
      const { session } = message.step.update;
      const copy = this.#copies.get(session);
      if (copy && !copy.apply(message.step) && (session === this.current || session === this.beside)) this.#watch();
      if (copy) this.#settle(session, copy);
      if (!message.step.update.all) this.#fresh(message.step);
    } else if ("row" in message) {
      const old = this.rows.get(message.row.id);
      const row = this.#take(message.row);
      this.heard?.(row, old);
      if (row.unread && (row.id === this.current || row.id === this.beside) && !document.hidden) this.to(row.id, { unread: false });
    } else if ("worker" in message) {
      this.heardWorker?.(message.worker, this.workers.get(message.worker.name));
      this.workers.set(message.worker.name, message.worker);
    } else if ("no_worker" in message) {
      this.workers.delete(message.no_worker);
    } else if ("gone" in message) {
      this.#forget(message.gone);
    } else if ("accepted" in message) {
      const mark = (c: Command) => (c.id === message.accepted ? { ...c, accepted: true } : c);
      this.#keep(this.commands.map(mark));
    } else if ("done" in message) {
      this.#done(message.done.id, message.done.answer);
    } else if ("news" in message) {
      this.#news(message.news.news);
    } else if ("refused" in message) {
      this.state = "refused";
    }
  }

  #done(id: string, answer: Result) {
    const waited = this.#answers.has(id);
    this.#answers.get(id)?.(answer);
    this.#answers.delete(id);
    if ("Err" in answer) this.problem = said(answer.Err);
    const sent = this.commands.find((c) => c.id === id);
    const prompt = sent && promptOf(sent.what);
    // Who waits for a new session still has what it was to be told.
    if (prompt && "Err" in answer && (sent!.message || !waited)) this.#giveBack(sent!.message?.session ?? null, prompt);
    else if (prompt && "Ok" in answer && !sent!.message && localStorage.getItem(NEW_DRAFT) === prompt.text) localStorage.removeItem(NEW_DRAFT);
    const keep = (c: Command) => c.id !== id || (c.message && "Ok" in answer);
    this.#keep(this.commands.filter(keep).map((c) => (c.id === id ? { ...c, accepted: true, done: true } : c)));
    // It is in the conversation by then, or will never be.
    setTimeout(() => this.#keep(this.commands.filter((c) => c.id !== id)), 3000);
  }

  /** Messages that have arrived in the conversation are not shown as on their way any more. */
  #settle(session: string, copy: Copy) {
    if (!this.commands.some((c) => c.done && c.message?.session === session)) return;
    const recent = copy.entries.slice(-20).flatMap(({ item }) => (item.kind === "user" ? [item.text] : []));
    const there = new Set([...recent, ...(copy.head?.meta.queue ?? []).map((p) => p.text)]);
    this.#keep(this.commands.filter((c) => !(c.done && c.message?.session === session && there.has(c.message.text))));
  }

  #news(news: Record<string, unknown>) {
    const message = news.message as [string, string] | undefined;
    if (message && message[0] !== "info") this.problem = said(message[1]);
    // A refused first message stays in the conversation, so only an unsent one goes back to the box.
    const back = news.unsent as [string, Prompt] | undefined;
    // Every window hears of it, only the one that sent it takes it back.
    if (back && this.#mine.delete(back[1].text)) this.#giveBack(back[0], back[1]);
  }

  #fresh({ update: { session, items } }: Step) {
    for (const [, change] of items) {
      if (!("whole" in change)) continue;
      const tab = session === this.current ? freshIn(change.whole) : session === this.beside && change.whole.kind === "assistant" ? "side" : null;
      if (tab) view.mark(tab);
    }
  }

  #take(row: Row): Row {
    const shown = { ...row, title: titled(row.title) };
    this.rows.set(row.id, shown);
    return shown;
  }

  #forget(id: string) {
    this.rows.delete(id);
    this.#copies.delete(id);
    if (this.beside === id) this.beside = null;
    if (this.current === id) this.open(null);
  }
}

export const link = new Link();
